//! A history of the connections that pass through the router: which machine
//! talked to which address, when, for how long and how much, with the name
//! of the site, the country and the company behind the address where those
//! can be worked out. It stays on the router.
//!
//! No packet is copied. The pieces come from what the router already does:
//!   - connections: the firewall tracks every one. `conntrack -E` reports
//!     each as it begins and ends, with its byte counts once accounting is
//!     switched on;
//!   - names: machines ask the router's own DNS server before they connect.
//!     Its log, written with `log-queries=extra`, says which machine asked
//!     for which name and which addresses it was given. A machine that looks
//!     names up elsewhere (its own encrypted DNS) is shown by address only;
//!   - machines: the neighbour table says which hardware address has which
//!     address, so a machine keeps its history when its address changes;
//!   - countries and companies: a table of address ranges, downloaded to the
//!     router (see `geo`). It says where an address is registered, which for
//!     a large network is not always where the server is.
//!
//! A connection is recorded when it ends, which the kernel reports after its
//! own timeout (up to two minutes after the last packet for TCP), so its
//! length is slightly long. Connections still open are kept apart and shown
//! as open; their byte counts are refreshed from `conntrack -L` when asked.
//!
//! History is held in memory for fast questions and appended to one file a
//! day under `/var/lib/lignite/traffic`, so it survives a restart. Each day
//! has its own table of names, so forgetting a day is deleting two files.

use crate::sys::{now, Sys};
use lignite_core::config::{Config, ZoneKind};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};

pub const DIR: &str = "/var/lib/lignite/traffic";
const NONE: u32 = u32::MAX;
/// Bytes of one connection on disk.
const REC_BYTES: usize = 80;
/// What a connection costs in memory, with its share of the names.
const REC_MEMORY: usize = 96;
/// Open connections kept at most; a router's own table is rarely larger.
const MAX_OPEN: usize = 400_000;

// ---- addresses -----------------------------------------------------------------

/// An address as one number: IPv4 is written as an IPv4-mapped IPv6 address.
pub fn key(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v4) => u128::from(v4.to_ipv6_mapped()),
        IpAddr::V6(v6) => u128::from(v6),
    }
}

pub fn address(key: u128) -> IpAddr {
    let v6 = Ipv6Addr::from(key);
    v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
}

fn v4_of(key: u128) -> Option<u32> {
    Ipv6Addr::from(key).to_ipv4_mapped().map(u32::from)
}

/// Addresses nothing can be said about: no single machine, or this one.
fn unroutable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_unspecified() || a.is_loopback() || a.is_multicast() || a.is_broadcast() || a.is_link_local(),
        IpAddr::V6(a) => a.is_unspecified() || a.is_loopback() || a.is_multicast() || (a.segments()[0] & 0xffc0) == 0xfe80,
    }
}

// ---- what the firewall reports -------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Tuple {
    pub src: IpAddr,
    pub dst: IpAddr,
    pub sport: u16,
    pub dport: u16,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    New,
    Destroy,
    /// A line of `conntrack -L`: the connection as it stands.
    Listed,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub event: Event,
    pub proto: u8,
    /// As the machine that began it sent it.
    pub orig: Tuple,
    /// As the answers come back, after any address translation.
    pub reply: Tuple,
    /// How long it has existed, when the kernel keeps time.
    pub secs: Option<u32>,
}

/// One line of `conntrack -E` or `conntrack -L`, such as
/// `[DESTROY] tcp 6 src=192.168.10.30 dst=142.250.72.14 sport=51234 dport=443 packets=12 bytes=1823 src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234 packets=10 bytes=5231 [ASSURED] delta-time=12`.
/// A timestamp or address family in front is skipped.
pub fn parse_conntrack(line: &str) -> Option<Entry> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let first = words.iter().position(|w| w.starts_with("src="))?;
    let event = if words.contains(&"[NEW]") {
        Event::New
    } else if words.contains(&"[DESTROY]") {
        Event::Destroy
    } else if words.iter().any(|w| w.starts_with('[') && w.ends_with(']') && w[1..].starts_with(|c: char| c.is_ascii_uppercase()) && !matches!(*w, "[ASSURED]" | "[UNREPLIED]" | "[OFFLOAD]" | "[HW_OFFLOAD]")) {
        Event::Other
    } else {
        Event::Listed
    };
    // In front of the addresses: an optional `ipv4 2`, then `tcp 6`, then for
    // a connection that is not ending its timeout and state.
    let mut lead = words[..first].iter().filter(|w| !w.starts_with('['));
    let mut name = lead.next()?;
    if matches!(*name, "ipv4" | "ipv6") {
        lead.next()?;
        name = lead.next()?;
    }
    let _ = name;
    let proto: u8 = lead.next()?.parse().ok()?;
    let blank = || Tuple { src: IpAddr::V4(Ipv4Addr::UNSPECIFIED), dst: IpAddr::V4(Ipv4Addr::UNSPECIFIED), sport: 0, dport: 0, bytes: 0 };
    let (mut orig, mut reply) = (blank(), blank());
    let (mut sources, mut secs) = (0, None);
    for word in &words[first..] {
        let Some((field, value)) = word.split_once('=') else { continue };
        if field == "src" {
            sources += 1;
        }
        let tuple = if sources <= 1 { &mut orig } else { &mut reply };
        match field {
            "src" => tuple.src = value.parse().ok()?,
            "dst" => tuple.dst = value.parse().ok()?,
            // A ping has no ports; its identifier tells one from another.
            "sport" | "id" => tuple.sport = value.parse().unwrap_or(0),
            "dport" => tuple.dport = value.parse().unwrap_or(0),
            "bytes" => tuple.bytes = value.parse().unwrap_or(0),
            "delta-time" => secs = value.parse().ok(),
            _ => {}
        }
    }
    (sources >= 2).then_some(Entry { event, proto, orig, reply, secs })
}

// ---- whose side an address is on ------------------------------------------------

/// The addresses that are the router's own networks and the router itself.
#[derive(Default, Clone, Debug)]
pub struct Locals {
    /// A network's first address, its mask, its name, and whether its machines are recorded.
    nets: Vec<(u128, u128, String, bool)>,
    router: HashSet<u128>,
}

/// The addresses of the router's interfaces, from `ip -json addr`: interface, address, prefix length.
pub fn parse_addresses(json: &str) -> Vec<(String, IpAddr, u8)> {
    let Ok(serde_json::Value::Array(links)) = serde_json::from_str(json) else { return vec![] };
    let mut out = vec![];
    for link in &links {
        let Some(name) = link["ifname"].as_str() else { continue };
        for a in link["addr_info"].as_array().into_iter().flatten() {
            if let (Some(ip), Some(len)) = (a["local"].as_str().and_then(|s| s.parse().ok()), a["prefixlen"].as_u64()) {
                out.push((name.to_string(), ip, len as u8));
            }
        }
    }
    out
}

impl Locals {
    /// The local networks of a configuration, with the IPv6 prefixes their
    /// interfaces have at the moment (those are handed out by the provider
    /// and can change).
    pub fn new(cfg: &Config, addresses: &[(String, IpAddr, u8)]) -> Self {
        let wanted = |name: &str| cfg.traffic.networks.is_empty() || cfg.traffic.networks.iter().any(|n| n == name);
        let mask = |bits: u32| if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
        let mut locals = Locals::default();
        let zones = cfg.zones();
        for z in zones.iter().filter(|z| z.kind != ZoneKind::Wan) {
            if let Some(c) = z.cidr {
                let m = mask(96 + u32::from(c.prefix));
                locals.nets.push((key(IpAddr::V4(c.addr)) & m, m, z.name.clone(), wanted(&z.name)));
            }
            for (_, ip, len) in addresses.iter().filter(|(ifname, ip, _)| ifname == &z.ifname && ip.is_ipv6() && !unroutable(*ip)) {
                let m = mask(u32::from(*len));
                locals.nets.push((key(*ip) & m, m, z.name.clone(), wanted(&z.name)));
            }
        }
        locals.router = addresses.iter().map(|(_, ip, _)| key(*ip)).chain(zones.iter().filter_map(|z| z.cidr).map(|c| key(IpAddr::V4(c.addr)))).collect();
        locals
    }

    fn network(&self, ip: u128) -> Option<(&str, bool)> {
        self.nets.iter().find(|(base, mask, _, _)| ip & mask == *base).map(|(_, _, name, recorded)| (name.as_str(), *recorded))
    }

    fn is_router(&self, ip: u128) -> bool {
        self.router.contains(&ip)
    }
}

pub const OUT: u8 = 0;
pub const IN: u8 = 1;
pub const LOCAL: u8 = 2;

/// A connection from the point of view of the local machine in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// `OUT`: a local machine (or the router) reached out. `IN`: something
    /// outside reached a local machine. `LOCAL`: between two local networks.
    pub dir: u8,
    pub local: u128,
    pub remote: u128,
    /// The port on the side that was connected to.
    pub port: u16,
    /// The local machine's network; none for the router itself.
    pub network: Option<String>,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

/// Decides whether a connection belongs in the history and who is who in
/// it. Left out: anything to the router itself (DNS questions, the console),
/// traffic within one network, broadcasts, and networks not being recorded.
pub fn classify(e: &Entry, locals: &Locals) -> Option<Seen> {
    if [e.orig.src, e.orig.dst].into_iter().any(unroutable) {
        return None;
    }
    let (from, to, answered_by) = (key(e.orig.src), key(e.orig.dst), key(e.reply.src));
    let seen = |dir, local, remote, network: Option<&str>| {
        // Sent by the local machine and received by it, whichever side began.
        let (bytes_out, bytes_in) = if dir == IN { (e.reply.bytes, e.orig.bytes) } else { (e.orig.bytes, e.reply.bytes) };
        Some(Seen { dir, local, remote, port: e.orig.dport, network: network.map(str::to_string), bytes_out, bytes_in })
    };
    if locals.is_router(from) {
        return if locals.is_router(to) || locals.network(to).is_some() { None } else { seen(OUT, from, to, None) };
    }
    match locals.network(from) {
        Some((_, false)) => None,
        Some((network, true)) => {
            // To one of the router's addresses only counts when the router passed it on elsewhere.
            let target = if !locals.is_router(to) {
                to
            } else if answered_by != to && !locals.is_router(answered_by) && !unroutable(e.reply.src) {
                answered_by
            } else {
                return None;
            };
            match locals.network(target) {
                Some((other, _)) if other == network => None,
                Some(_) => seen(LOCAL, from, target, Some(network)),
                None => seen(OUT, from, target, Some(network)),
            }
        }
        // Begun outside: recorded when it was let through to a local machine.
        None => match locals.network(answered_by) {
            Some((network, true)) if !locals.is_router(answered_by) => seen(IN, answered_by, from, Some(network)),
            _ => None,
        },
    }
}

// ---- the names machines asked for ------------------------------------------------

const NAME_KEEP_SECS: u64 = 48 * 3600;
const MAX_NAMES: usize = 400_000;

/// Which name each machine was looking for when it got an address.
#[derive(Default)]
pub struct Names {
    /// Requests in progress: (request number, who asked) -> the name asked for.
    asking: HashMap<(u64, String), (Box<str>, u64)>,
    /// (machine, address it was given) -> the name it asked for.
    by_pair: HashMap<(u128, u128), (Box<str>, u64)>,
    /// The last name any machine was given this address for.
    by_address: HashMap<u128, (Box<str>, u64)>,
    offset: u64,
}

impl Names {
    /// Takes one line of the DNS server's log, such as
    /// `Dec 29 12:00:01 dnsmasq[812]: 1234 192.168.10.30/51234 reply e1.cdn.example is 203.0.113.9`.
    pub fn feed(&mut self, line: &str, time: u64) {
        let Some((_, message)) = line.split_once("]: ") else { return };
        let mut words: Vec<&str> = message.split_whitespace().collect();
        let request = (words.len() > 2 && words[0].bytes().all(|b| b.is_ascii_digit()) && words[1].contains('/')).then(|| (words[0].parse::<u64>().unwrap_or(0), words[1].to_string()));
        if request.is_some() {
            words.drain(..2);
        }
        match words.as_slice() {
            [q, name, "from", _] if q.starts_with("query[") => {
                // Only questions for addresses lead to connections.
                if let (Some(request), true) = (request, matches!(*q, "query[A]" | "query[AAAA]" | "query[HTTPS]")) {
                    if self.asking.len() > 20_000 {
                        self.asking.retain(|_, (_, t)| time.saturating_sub(*t) < 60);
                    }
                    self.asking.insert(request, (name.to_ascii_lowercase().into(), time));
                }
            }
            [_, name, "is", answer] => {
                let Ok(ip) = answer.parse::<IpAddr>() else { return };
                if unroutable(ip) {
                    return; // a blocked name is answered with 0.0.0.0
                }
                // The name asked for, not the last link of a chain of aliases.
                let asked: Box<str> = request.as_ref().and_then(|r| self.asking.get(r)).map(|(n, _)| n.clone()).unwrap_or_else(|| name.to_ascii_lowercase().into());
                if let Some(client) = request.as_ref().and_then(|(_, who)| who.rsplit_once('/')).and_then(|(a, _)| a.parse::<IpAddr>().ok()) {
                    self.by_pair.insert((key(client), key(ip)), (asked.clone(), time));
                }
                self.by_address.insert(key(ip), (asked, time));
                if self.by_pair.len() > MAX_NAMES || self.by_address.len() > MAX_NAMES {
                    self.by_pair.retain(|_, (_, t)| time.saturating_sub(*t) < NAME_KEEP_SECS / 4);
                    self.by_address.retain(|_, (_, t)| time.saturating_sub(*t) < NAME_KEEP_SECS / 4);
                }
            }
            _ => {}
        }
    }

    /// The name a machine had in mind for an address: what it asked for
    /// itself, else what another machine was told the address is.
    pub fn lookup(&self, client: u128, remote: u128, time: u64) -> Option<&str> {
        let fresh = |entry: &&(Box<str>, u64)| time.saturating_sub(entry.1) < NAME_KEEP_SECS;
        self.by_pair.get(&(client, remote)).filter(fresh).or_else(|| self.by_address.get(&remote).filter(fresh)).map(|(name, _)| &**name)
    }

    pub fn len(&self) -> usize {
        self.by_address.len()
    }

    /// Reads what the DNS server has added to its log since the last call.
    pub fn poll(&mut self, sys: &Sys, time: u64) {
        let Ok(mut file) = std::fs::File::open(sys.path(lignite_core::render::DNS_LOG)) else { return };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0; // rotated
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut text = String::new();
        if file.take(16 << 20).read_to_string(&mut text).is_err() {
            self.offset = len;
            return;
        }
        let complete = text.rfind('\n').map_or(0, |i| i + 1);
        for line in text[..complete].lines() {
            self.feed(line, time);
        }
        self.offset += complete as u64;
    }
}

/// The part of a name that stands for the site: `www.example.com` and
/// `cdn.example.com` are both `example.com`. Without the full list of public
/// suffixes this knows the common two-part ones (`co.uk`, `com.au`).
pub fn site_of(name: &str) -> &str {
    const SECOND_LEVEL: &[&str] = &["co", "com", "net", "org", "ac", "gov", "edu", "ne", "or", "go", "gob", "nom", "mil"];
    let labels: Vec<usize> = std::iter::once(0).chain(name.match_indices('.').map(|(i, _)| i + 1)).collect();
    if labels.len() <= 2 {
        return name;
    }
    let last = &name[labels[labels.len() - 1]..];
    let second = &name[labels[labels.len() - 2]..labels[labels.len() - 1] - 1];
    let keep = if last.len() == 2 && SECOND_LEVEL.contains(&second) { 3 } else { 2 };
    &name[labels[labels.len() - keep.min(labels.len())]..]
}

// ---- countries and companies -----------------------------------------------------

pub mod geo {
    //! Which country an address is registered in and which network it
    //! belongs to, from tables of address ranges downloaded to the router.
    //! The tables are DB-IP's free "Lite" ones (https://db-ip.com, Creative
    //! Commons Attribution 4.0): one file a month, fetched by the router
    //! itself. Lookups happen here; no address is ever sent anywhere.
    //!
    //! Two layouts are read: DB-IP's (`first,last,value`) and the one with a
    //! network in CIDR form in front (`network,...`), which other free
    //! tables use.

    use super::v4_of;
    use crate::sys::{now, Sys};
    use serde::{Deserialize, Serialize};
    use std::collections::HashMap;
    use std::net::IpAddr;

    pub const DIR: &str = "/var/lib/lignite/geo";
    pub const COUNTRY_FILE: &str = "/var/lib/lignite/geo/country.csv.gz";
    pub const NETWORK_FILE: &str = "/var/lib/lignite/geo/asn.csv.gz";
    pub const META_FILE: &str = "/var/lib/lignite/geo/meta.json";
    const MAX_BYTES: &str = "67108864";
    /// A failed download is tried again after this long.
    const RETRY_SECS: u64 = 6 * 3600;

    #[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Meta {
        /// The month of the tables on disk: `2026-12`.
        pub month: Option<String>,
        pub updated: Option<u64>,
        pub tried: Option<u64>,
        pub error: Option<String>,
    }

    #[derive(Default)]
    struct Ranges<T> {
        v4: Vec<(u32, u32, T)>,
        v6: Vec<(u128, u128, T)>,
    }

    impl<T: Copy> Ranges<T> {
        fn add(&mut self, first: IpAddr, last: IpAddr, value: T) {
            match (first, last) {
                (IpAddr::V4(a), IpAddr::V4(b)) => self.v4.push((a.into(), b.into(), value)),
                (IpAddr::V6(a), IpAddr::V6(b)) => self.v6.push((a.into(), b.into(), value)),
                _ => {}
            }
        }
        fn sort(&mut self) {
            self.v4.sort_unstable_by_key(|r| r.0);
            self.v6.sort_unstable_by_key(|r| r.0);
        }
        fn find(&self, ip: u128) -> Option<T> {
            fn within<K: Ord + Copy, T: Copy>(ranges: &[(K, K, T)], at: K) -> Option<T> {
                let after = ranges.partition_point(|r| r.0 <= at);
                ranges[..after].last().filter(|r| at <= r.1).map(|r| r.2)
            }
            match v4_of(ip) {
                Some(v4) => within(&self.v4, v4),
                None => within(&self.v6, ip),
            }
        }
        fn len(&self) -> usize {
            self.v4.len() + self.v6.len()
        }
    }

    #[derive(Default)]
    pub struct Geo {
        countries: Ranges<[u8; 2]>,
        networks: Ranges<u32>,
        owners: HashMap<u32, Box<str>>,
        pub meta: Meta,
    }

    /// The fields of one line of a CSV file, with quoted fields unwrapped.
    pub fn fields(line: &str) -> Vec<String> {
        let (mut out, mut field, mut quoted) = (vec![], String::new(), false);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = !quoted,
                ',' if !quoted => out.push(std::mem::take(&mut field)),
                _ => field.push(c),
            }
        }
        out.push(field);
        out
    }

    /// The first and last address of a range given as two addresses or as `network/length`.
    fn range(columns: &[String]) -> Option<(IpAddr, IpAddr, usize)> {
        let first = columns.first()?;
        if let Some((network, length)) = first.split_once('/') {
            let (ip, bits): (IpAddr, u32) = (network.parse().ok()?, length.parse().ok()?);
            let last = match ip {
                IpAddr::V4(a) if bits <= 32 => IpAddr::V4((u32::from(a) | u32::MAX.checked_shr(bits).unwrap_or(0)).into()),
                IpAddr::V6(a) if bits <= 128 => IpAddr::V6((u128::from(a) | u128::MAX.checked_shr(bits).unwrap_or(0)).into()),
                _ => return None,
            };
            return Some((ip, last, 1));
        }
        Some((first.parse().ok()?, columns.get(1)?.parse().ok()?, 2))
    }

    impl Geo {
        /// Reads a table of countries: `1.0.0.0,1.0.0.255,AU` or `1.0.0.0/24,OC,AU,Australia`.
        pub fn read_countries(&mut self, csv: &str) {
            for line in csv.lines() {
                let columns = fields(line);
                let Some((first, last, used)) = range(&columns) else { continue };
                // With a network in front the country is the first two-letter column that is not a continent's.
                let code = if used == 2 { columns.get(2) } else { columns.get(2).or(columns.get(1)) };
                if let Some(code) = code.map(|c| c.trim().as_bytes()).filter(|c| c.len() == 2 && c != b"ZZ" && c.iter().all(u8::is_ascii_uppercase)) {
                    self.countries.add(first, last, [code[0], code[1]]);
                }
            }
            self.countries.sort();
        }

        /// Reads a table of networks: `1.0.0.0,1.0.0.255,13335,"Cloudflare, Inc."` or
        /// `1.0.4.0/22,38803,AU,GTELECOM-AS-AP,Gtelecom Pty Ltd,gtelecom.com.au`.
        pub fn read_networks(&mut self, csv: &str) {
            for line in csv.lines() {
                let columns = fields(line);
                let Some((first, last, used)) = range(&columns) else { continue };
                let Some(number) = columns.get(used).and_then(|n| n.trim().trim_start_matches("AS").parse::<u32>().ok()).filter(|n| *n != 0) else { continue };
                self.networks.add(first, last, number);
                let owner = if used == 2 { columns.get(3) } else { columns.get(4).filter(|o| !o.is_empty()).or(columns.get(3)) };
                if let Some(owner) = owner.map(|o| o.trim()).filter(|o| !o.is_empty()) {
                    self.owners.entry(number).or_insert_with(|| owner.into());
                }
            }
            self.networks.sort();
        }

        /// The two-letter code of the country an address is registered in, or zeros.
        pub fn country(&self, ip: u128) -> [u8; 2] {
            self.countries.find(ip).unwrap_or([0, 0])
        }

        /// The number of the network (autonomous system) an address belongs to, or 0.
        pub fn network(&self, ip: u128) -> u32 {
            self.networks.find(ip).unwrap_or(0)
        }

        pub fn owner(&self, network: u32) -> Option<&str> {
            self.owners.get(&network).map(|o| &**o)
        }

        pub fn loaded(&self) -> bool {
            self.countries.len() > 0
        }

        pub fn sizes(&self) -> (usize, usize) {
            (self.countries.len(), self.networks.len())
        }

        /// Reads the tables on disk, if they are there.
        pub fn load(sys: &Sys) -> Self {
            let mut geo = Geo { meta: sys.read(META_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(), ..Default::default() };
            let unpack = |file: &str| -> Option<String> {
                if !sys.exists(file) {
                    return None;
                }
                let out = std::process::Command::new("gzip").arg("-dc").arg(sys.path(file)).stderr(std::process::Stdio::null()).output().ok()?;
                out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
            };
            if let Some(csv) = unpack(COUNTRY_FILE) {
                geo.read_countries(&csv);
            }
            if let Some(csv) = unpack(NETWORK_FILE) {
                geo.read_networks(&csv);
            }
            geo
        }
    }

    /// `2026-12` for a time, and the month before it.
    pub fn months(time: u64) -> [String; 2] {
        let stamp = crate::telemetry::utc_timestamp(time);
        let (year, month): (u32, u32) = (stamp[..4].parse().unwrap_or(1970), stamp[5..7].parse().unwrap_or(1));
        let before = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
        [format!("{year:04}-{month:02}"), format!("{:04}-{:02}", before.0, before.1)]
    }

    /// Whether to fetch the tables: there are none, or they are from an
    /// earlier month. A new month's tables can be a day or two late, so
    /// after a failure the next try waits.
    pub fn stale(meta: &Meta, have: bool, time: u64) -> bool {
        let [this_month, _] = months(time);
        let waited = meta.tried.is_none_or(|t| time.saturating_sub(t) >= RETRY_SECS);
        waited && (!have || meta.month.as_deref() != Some(&this_month))
    }

    /// Downloads this month's tables, or last month's when this month's are
    /// not out yet. Nothing is replaced unless both files arrived whole.
    pub fn refresh(sys: &Sys) -> Meta {
        let mut meta: Meta = sys.read(META_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let time = now();
        meta.tried = Some(time);
        let _ = sys.mkdir(DIR, 0o755);
        let mut problem = String::from("not fetched in dry-run mode");
        for month in months(time) {
            if meta.month.as_deref() == Some(&month) && sys.exists(COUNTRY_FILE) && sys.exists(NETWORK_FILE) {
                problem.clear();
                break; // what is on disk is the newest there is
            }
            let fetch = |kind: &str, to: &str| -> Result<(), String> {
                let part = sys.path(&format!("{to}.part"));
                let url = format!("https://download.db-ip.com/free/dbip-{kind}-lite-{month}.csv.gz");
                let out = crate::fetch::download(sys, &["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "15", "--max-time", "300", "--max-filesize", MAX_BYTES, "-o", &part.to_string_lossy()], &url, &mut |_, _| {});
                if out.output.skipped {
                    return Err("not fetched in dry-run mode".into());
                }
                if !out.output.ok {
                    return Err(format!("{url}: {}", out.output.reason()));
                }
                // A whole gzip file, not an error page.
                let whole = std::process::Command::new("gzip").arg("-t").arg(&part).status().is_ok_and(|s| s.success());
                if whole { Ok(()) } else { Err(format!("{url}: what arrived is not a complete file")) }
            };
            match fetch("country", COUNTRY_FILE).and_then(|()| fetch("asn", NETWORK_FILE)) {
                Ok(()) => {
                    for file in [COUNTRY_FILE, NETWORK_FILE] {
                        let _ = std::fs::rename(sys.path(&format!("{file}.part")), sys.path(file));
                    }
                    meta.month = Some(month);
                    meta.updated = Some(time);
                    problem.clear();
                    break;
                }
                Err(e) => problem = e,
            }
        }
        for file in [COUNTRY_FILE, NETWORK_FILE] {
            let _ = std::fs::remove_file(sys.path(&format!("{file}.part")));
        }
        meta.error = (!problem.is_empty()).then_some(problem);
        let _ = sys.write(META_FILE, &serde_json::to_string_pretty(&meta).unwrap_or_default(), 0o644);
        meta
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn at(ip: &str) -> u128 {
            crate::traffic::key(ip.parse().unwrap())
        }

        #[test]
        fn an_address_is_found_in_the_range_that_holds_it() {
            let mut geo = Geo::default();
            geo.read_countries("0.0.0.0,0.255.255.255,ZZ\n1.0.0.0,1.0.0.255,AU\n1.0.1.0,1.0.3.255,CN\n8.8.8.0,8.8.8.255,US\n2001:200::,2001:200:ffff:ffff:ffff:ffff:ffff:ffff,JP\n2a00:1450::,2a00:1450:ffff:ffff:ffff:ffff:ffff:ffff,IE\nnot,a,line\n");
            geo.read_networks("1.0.0.0,1.0.0.255,13335,\"Cloudflare, Inc.\"\n8.8.8.0,8.8.8.255,15169,Google LLC\n2a00:1450::,2a00:1450:ffff:ffff:ffff:ffff:ffff:ffff,15169,Google LLC\n1.0.64.0,1.0.127.255,18144,\"Enecom,Inc.\"\n");
            assert!(geo.loaded());
            assert_eq!(geo.sizes(), (5, 4));
            assert_eq!([geo.country(at("1.0.0.7")), geo.country(at("1.0.2.200")), geo.country(at("8.8.8.8")), geo.country(at("2001:200::1")), geo.country(at("2a00:1450:4001::8a"))], [*b"AU", *b"CN", *b"US", *b"JP", *b"IE"]);
            // Between ranges, before the first, after the last, and the placeholder for "nobody's".
            assert_eq!([geo.country(at("1.0.4.1")), geo.country(at("0.1.2.3")), geo.country(at("200.1.1.1")), geo.country(at("2001:100::1")), geo.country(at("::1"))], [[0, 0]; 5]);
            assert_eq!([geo.network(at("1.0.0.1")), geo.network(at("8.8.8.8")), geo.network(at("2a00:1450::1")), geo.network(at("9.9.9.9"))], [13335, 15169, 15169, 0]);
            assert_eq!([geo.owner(13335), geo.owner(18144), geo.owner(15169), geo.owner(7)], [Some("Cloudflare, Inc."), Some("Enecom,Inc."), Some("Google LLC"), None]);
        }

        #[test]
        fn tables_with_a_network_in_front_are_read_too() {
            let mut geo = Geo::default();
            geo.read_countries("network,continent_code,country_code,country_name\n104.220.212.249/32,NA,US,United States\n1.0.4.0/22,OC,AU,Australia\n2c0f:fb50::/32,AF,KE,Kenya\n");
            geo.read_networks("network,asn,country_code,name,org,domain\n1.0.4.0/22,38803,AU,GTELECOM-AS-AP,Gtelecom Pty Ltd,gtelecom.com.au\n2c0f:fb50::/32,AS37100,KE,SEACOM-AS,,seacom.com\n");
            assert_eq!([geo.country(at("104.220.212.249")), geo.country(at("104.220.212.250")), geo.country(at("1.0.7.255")), geo.country(at("1.0.8.0")), geo.country(at("2c0f:fb50:1::1"))], [*b"US", [0, 0], *b"AU", [0, 0], *b"KE"]);
            assert_eq!([geo.network(at("1.0.5.1")), geo.network(at("2c0f:fb50::9"))], [38803, 37100]);
            // The organisation, or the network's own name when no organisation is given.
            assert_eq!([geo.owner(38803), geo.owner(37100)], [Some("Gtelecom Pty Ltd"), Some("SEACOM-AS")]);
        }

        #[test]
        fn quoted_fields_keep_their_commas() {
            assert_eq!(fields("1.0.0.0,1.0.0.255,13335,\"Cloudflare, Inc.\""), ["1.0.0.0", "1.0.0.255", "13335", "Cloudflare, Inc."]);
            assert_eq!(fields("a,\"say \"\"hi\"\"\",,b"), ["a", "say \"hi\"", "", "b"]);
        }

        #[test]
        fn new_tables_are_wanted_once_a_month_and_not_asked_for_in_a_loop() {
            // 2026-12-29 12:00:00 UTC.
            let time = 1_798_545_600;
            assert_eq!(months(time), ["2026-12".to_string(), "2026-11".to_string()]);
            assert_eq!(months(1_767_225_600), ["2026-01".to_string(), "2025-12".to_string()]);
            let meta = |month: Option<&str>, tried: Option<u64>| Meta { month: month.map(str::to_string), tried, ..Default::default() };
            assert!(stale(&meta(None, None), false, time), "nothing yet");
            assert!(stale(&meta(Some("2026-11"), Some(time - 7 * 3600)), true, time), "last month's");
            assert!(!stale(&meta(Some("2026-11"), Some(time - 3600)), true, time), "tried an hour ago: wait");
            assert!(!stale(&meta(Some("2026-12"), Some(time - 30 * 86400)), true, time), "this month's");
            assert!(stale(&meta(Some("2026-12"), Some(time - 30 * 86400)), false, time), "the files are gone");
            // A dry run fetches nothing and says so.
            let dir = std::env::temp_dir().join(format!("lignite-geo-{}", std::process::id()));
            let sys = Sys::new(Some(dir.clone()), false);
            let after = refresh(&sys);
            assert_eq!((after.month, after.error.as_deref()), (None, Some("not fetched in dry-run mode")));
            assert!(!Geo::load(&sys).loaded());
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

// ---- the history ------------------------------------------------------------------

/// One finished connection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rec {
    /// When it ended (seconds since 1970) and how long it lasted.
    pub end: u32,
    pub secs: u32,
    pub local: u128,
    pub remote: u128,
    pub bytes_out: u64,
    pub bytes_in: u64,
    /// Numbers of strings: the machine's hardware address, the name it asked for, its network.
    pub device: u32,
    pub name: u32,
    pub network: u32,
    /// The number of the network the remote address belongs to, or 0.
    pub owner: u32,
    pub port: u16,
    pub country: [u8; 2],
    pub proto: u8,
    pub dir: u8,
}

impl Rec {
    fn write(&self, ids: impl Fn(u32) -> u32, out: &mut Vec<u8>) {
        out.extend(self.end.to_le_bytes());
        out.extend(self.secs.to_le_bytes());
        out.extend(self.local.to_le_bytes());
        out.extend(self.remote.to_le_bytes());
        out.extend(self.bytes_out.to_le_bytes());
        out.extend(self.bytes_in.to_le_bytes());
        for id in [self.device, self.name, self.network] {
            out.extend(ids(id).to_le_bytes());
        }
        out.extend(self.owner.to_le_bytes());
        out.extend(self.port.to_le_bytes());
        out.extend(self.country);
        out.extend([self.proto, self.dir, 0, 0]);
    }

    fn read(b: &[u8], ids: impl Fn(u32) -> u32) -> Rec {
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let u128_at = |i: usize| u128::from_le_bytes(b[i..i + 16].try_into().unwrap());
        Rec {
            end: u32_at(0),
            secs: u32_at(4),
            local: u128_at(8),
            remote: u128_at(24),
            bytes_out: u64_at(40),
            bytes_in: u64_at(48),
            device: ids(u32_at(56)),
            name: ids(u32_at(60)),
            network: ids(u32_at(64)),
            owner: u32_at(68),
            port: u16::from_le_bytes([b[72], b[73]]),
            country: [b[74], b[75]],
            proto: b[76],
            dir: b[77],
        }
    }
}

/// Every string once, by number.
#[derive(Default)]
pub struct Strings {
    numbers: HashMap<Box<str>, u32>,
    list: Vec<Box<str>>,
    bytes: usize,
}

impl Strings {
    pub fn number(&mut self, text: &str) -> u32 {
        if let Some(n) = self.numbers.get(text) {
            return *n;
        }
        let n = self.list.len() as u32;
        let text: Box<str> = text.replace(['\n', '\r'], " ").into();
        self.bytes += text.len() * 2 + 48;
        self.numbers.insert(text.clone(), n);
        self.list.push(text);
        n
    }

    pub fn get(&self, n: u32) -> Option<&str> {
        self.list.get(n as usize).map(|s| &**s)
    }

    pub fn find(&self, text: &str) -> Option<u32> {
        self.numbers.get(text).copied()
    }
}

/// The day a time falls on, counted from 1970.
fn day_of(time: u32) -> u32 {
    time / 86_400
}

/// The file a day's names are appended to, and which of them are in it.
#[derive(Default)]
struct DayNames {
    day: u32,
    /// Number here -> number in the day's file.
    in_file: HashMap<u32, u32>,
}

#[derive(Default)]
pub struct Store {
    pub recs: VecDeque<Rec>,
    pub strings: Strings,
    /// Not yet on disk.
    unwritten: Vec<Rec>,
    writing: DayNames,
    /// The most connections held, from the memory allowed.
    pub room: usize,
}

impl Store {
    pub fn with_room(memory_mb: u32) -> Self {
        Store { room: (memory_mb as usize * 1_048_576 / REC_MEMORY).max(1000), ..Default::default() }
    }

    pub fn memory(&self) -> usize {
        self.recs.len() * std::mem::size_of::<Rec>() + self.strings.bytes
    }

    pub fn push(&mut self, rec: Rec) {
        while self.recs.len() >= self.room {
            self.recs.pop_front();
        }
        self.recs.push_back(rec);
        self.unwritten.push(rec);
    }

    fn files(sys: &Sys) -> Vec<u32> {
        let mut days: Vec<u32> = sys.list(DIR).iter().filter_map(|f| f.strip_prefix("flows-")?.strip_suffix(".bin")?.parse().ok()).collect();
        days.sort_unstable();
        days
    }

    /// Reads back what is on disk, newest last, as much as there is room for.
    pub fn load(sys: &Sys, cfg_days: u32, memory_mb: u32, time: u64) -> Self {
        Self::load_with_room(sys, cfg_days, Store::with_room(memory_mb).room, time)
    }

    fn load_with_room(sys: &Sys, cfg_days: u32, room: usize, time: u64) -> Self {
        let mut store = Store { room, ..Default::default() };
        let oldest = day_of(time as u32).saturating_sub(cfg_days);
        let days: Vec<u32> = Self::files(sys).into_iter().filter(|d| *d >= oldest).collect();
        let sizes: Vec<usize> = days.iter().map(|d| std::fs::metadata(sys.path(&format!("{DIR}/flows-{d}.bin"))).map_or(0, |m| m.len() as usize / REC_BYTES)).collect();
        let mut skip = sizes.iter().sum::<usize>().saturating_sub(store.room);
        for (day, count) in days.iter().zip(sizes) {
            if skip >= count {
                skip -= count;
                continue;
            }
            let names: Vec<u32> = sys.read(&format!("{DIR}/names-{day}.txt")).unwrap_or_default().lines().map(|l| store.strings.number(l)).collect();
            let Ok(bytes) = std::fs::read(sys.path(&format!("{DIR}/flows-{day}.bin"))) else { continue };
            for i in skip..bytes.len() / REC_BYTES {
                store.recs.push_back(Rec::read(&bytes[i * REC_BYTES..(i + 1) * REC_BYTES], |n| names.get(n as usize).copied().unwrap_or(NONE)));
            }
            skip = 0;
        }
        store
    }

    /// Appends what has not been written yet to its day's files.
    pub fn flush(&mut self, sys: &Sys) -> std::io::Result<()> {
        if self.unwritten.is_empty() {
            return Ok(());
        }
        sys.mkdir(DIR, 0o700)?;
        let recs = std::mem::take(&mut self.unwritten);
        let mut at = 0;
        while at < recs.len() {
            let day = day_of(recs[at].end);
            let until = recs[at..].iter().position(|r| day_of(r.end) != day).map_or(recs.len(), |n| at + n);
            if self.writing.day != day || self.writing.in_file.is_empty() {
                // Pick up the names the day's file already has (after a restart, or a late arrival for yesterday).
                let known = sys.read(&format!("{DIR}/names-{day}.txt")).unwrap_or_default();
                self.writing = DayNames { day, in_file: known.lines().enumerate().map(|(i, l)| (self.strings.number(l), i as u32)).collect() };
            }
            let (mut names, mut bytes) = (String::new(), Vec::with_capacity((until - at) * REC_BYTES));
            for rec in &recs[at..until] {
                for id in [rec.device, rec.name, rec.network] {
                    if id != NONE && !self.writing.in_file.contains_key(&id) {
                        let n = self.writing.in_file.len() as u32;
                        self.writing.in_file.insert(id, n);
                        names.push_str(self.strings.get(id).unwrap_or(""));
                        names.push('\n');
                    }
                }
                rec.write(|id| if id == NONE { NONE } else { self.writing.in_file[&id] }, &mut bytes);
            }
            let append = |file: String, data: &[u8]| -> std::io::Result<()> {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(sys.path(&file))?.write_all(data)
            };
            // Names first: a connection must never point at a name that is not there.
            append(format!("{DIR}/names-{day}.txt"), names.as_bytes())?;
            append(format!("{DIR}/flows-{day}.bin"), &bytes)?;
            at = until;
        }
        Ok(())
    }

    /// Forgets what is older than the days kept, in memory and on disk.
    pub fn forget_old(&mut self, sys: &Sys, days: u32, time: u64) {
        let oldest = day_of(time as u32).saturating_sub(days);
        for day in Self::files(sys).into_iter().filter(|d| *d < oldest) {
            let _ = std::fs::remove_file(sys.path(&format!("{DIR}/flows-{day}.bin")));
            let _ = std::fs::remove_file(sys.path(&format!("{DIR}/names-{day}.txt")));
        }
        while self.recs.front().is_some_and(|r| day_of(r.end) < oldest) {
            self.recs.pop_front();
        }
    }

    /// Forgets everything.
    pub fn clear(&mut self, sys: &Sys) {
        let room = self.room;
        *self = Store { room, ..Default::default() };
        for file in sys.list(DIR) {
            let _ = std::fs::remove_file(sys.path(&format!("{DIR}/{file}")));
        }
    }
}

// ---- questions ---------------------------------------------------------------------

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Query {
    /// The span asked about, in seconds since 1970. `to` of 0 means now.
    pub from: u32,
    pub to: u32,
    /// A machine's hardware address, or an address.
    pub device: String,
    pub network: String,
    /// A two-letter country code.
    pub country: String,
    /// Part of a site's name.
    pub site: String,
    /// The number of a company's network.
    pub owner: String,
    /// `out`, `in` or `local`.
    pub dir: String,
    /// How many single connections to list.
    pub limit: usize,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Top {
    pub key: String,
    /// More to show beside the key: a company's name, a machine's address.
    pub label: Option<String>,
    pub connections: u64,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub time: u32,
    pub connections: u64,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub end: u32,
    pub secs: u32,
    pub open: bool,
    pub device: Option<String>,
    pub local: String,
    pub remote: String,
    pub port: u16,
    pub proto: u8,
    pub dir: &'static str,
    pub network: Option<String>,
    pub name: Option<String>,
    pub site: Option<String>,
    pub country: Option<String>,
    pub owner: Option<u32>,
    pub owner_name: Option<String>,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub from: u32,
    pub to: u32,
    pub bucket_secs: u32,
    pub connections: u64,
    pub open: u64,
    pub bytes_out: u64,
    pub bytes_in: u64,
    /// How many of the connections have no site name.
    pub unnamed: u64,
    pub timeline: Vec<Bucket>,
    pub devices: Vec<Top>,
    pub countries: Vec<Top>,
    pub sites: Vec<Top>,
    pub owners: Vec<Top>,
    pub flows: Vec<Flow>,
}

/// A step for a graph of a span of time: about a hundred steps of a round length.
pub fn bucket_secs(span: u32) -> u32 {
    const STEPS: [u32; 12] = [60, 300, 600, 900, 1800, 3600, 7200, 10_800, 21_600, 43_200, 86_400, 604_800];
    STEPS.into_iter().find(|s| span / s <= 100).unwrap_or(604_800)
}

const TOP: usize = 15;
const MAX_FLOWS: usize = 1000;

fn dir_name(dir: u8) -> &'static str {
    match dir {
        IN => "in",
        LOCAL => "local",
        _ => "out",
    }
}

fn tops<K: std::hash::Hash + Eq + Copy>(map: HashMap<K, (u64, u64, u64)>, describe: impl Fn(K) -> Option<(String, Option<String>)>) -> Vec<Top> {
    let mut all: Vec<(K, (u64, u64, u64))> = map.into_iter().collect();
    all.sort_by_key(|(_, t)| std::cmp::Reverse((t.1 + t.2, t.0)));
    all.into_iter().filter_map(|(k, (connections, bytes_out, bytes_in))| describe(k).map(|(key, label)| Top { key, label, connections, bytes_out, bytes_in })).take(TOP).collect()
}

// ---- a connection that is still open ----------------------------------------------

type OpenKey = (u8, u128, u128, u16, u16);

fn open_key(e: &Entry) -> OpenKey {
    (e.proto, key(e.orig.src), key(e.orig.dst), e.orig.sport, e.orig.dport)
}

#[derive(Clone, Copy, Debug)]
struct Open {
    rec: Rec,
    start: u32,
    /// When `conntrack -L` last showed it.
    listed: u32,
}

// ---- everything together ------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub store: Store,
    open: HashMap<OpenKey, Open>,
    pub names: Names,
    pub geo: geo::Geo,
    pub locals: Locals,
    /// Address -> hardware address, from the neighbour table.
    machines: HashMap<u128, u32>,
    /// What is being recorded, as last read from the configuration.
    pub enabled: bool,
    days: u32,
    pub loaded: bool,
    pub collecting: bool,
    pub problem: Option<String>,
    pub events: u64,
    pub unread: u64,
    looked: Looked,
    listed_at: u64,
}

/// When each of the slower chores was last done.
#[derive(Default)]
struct Looked {
    addresses: u64,
    machines: u64,
    flushed: u64,
    forgot: u64,
    geo: u64,
}

/// The neighbour table as address -> hardware address, from `ip -json neigh`. Both families.
pub fn parse_machines(json: &str) -> Vec<(IpAddr, String)> {
    let Ok(serde_json::Value::Array(entries)) = serde_json::from_str(json) else { return vec![] };
    entries.iter().filter_map(|e| Some((e["dst"].as_str()?.parse().ok()?, crate::devices::normalise_mac(e["lladdr"].as_str()?)?))).collect()
}

impl State {
    /// The history as it is on disk, for looking at without the daemon.
    pub fn from_disk(sys: &Sys, cfg: &Config, time: u64) -> Self {
        State { store: Store::load(sys, cfg.traffic.days, cfg.traffic.memory_mb, time), geo: geo::Geo::load(sys), loaded: true, ..Default::default() }
    }

    /// Fills in what is known about a connection the moment it is seen.
    fn record(&mut self, e: &Entry, seen: &Seen, time: u64) -> Rec {
        let name = self.names.lookup(seen.local, seen.remote, time).map(str::to_string);
        Rec {
            end: time as u32,
            secs: e.secs.unwrap_or(0),
            local: seen.local,
            remote: seen.remote,
            bytes_out: seen.bytes_out,
            bytes_in: seen.bytes_in,
            device: self.machines.get(&seen.local).copied().unwrap_or(NONE),
            name: name.map_or(NONE, |n| self.store.strings.number(&n)),
            network: seen.network.as_ref().map_or(NONE, |n| self.store.strings.number(n)),
            owner: self.geo.network(seen.remote),
            port: seen.port,
            country: self.geo.country(seen.remote),
            proto: e.proto,
            dir: seen.dir,
        }
    }

    /// Takes one report from the firewall.
    pub fn event(&mut self, e: &Entry, time: u64) {
        self.events += 1;
        let k = open_key(e);
        match e.event {
            Event::New | Event::Listed => {
                let Some(seen) = classify(e, &self.locals) else { return };
                let fresh = self.record(e, &seen, time);
                let start = (time as u32).saturating_sub(e.secs.unwrap_or(0));
                let room = self.open.len() < MAX_OPEN;
                match self.open.get_mut(&k) {
                    // Seen before: only the counts are news.
                    Some(open) => {
                        open.rec.bytes_out = fresh.bytes_out;
                        open.rec.bytes_in = fresh.bytes_in;
                        open.listed = time as u32;
                        if open.rec.name == NONE {
                            open.rec.name = fresh.name;
                        }
                    }
                    None if room => {
                        self.open.insert(k, Open { rec: fresh, start, listed: time as u32 });
                    }
                    None => {}
                }
            }
            Event::Destroy => {
                let was = self.open.remove(&k);
                let Some(seen) = classify(e, &self.locals) else { return };
                let mut rec = self.record(e, &seen, time);
                if let Some(was) = was {
                    // What was known when it began is the better answer: the name was fresh then.
                    if was.rec.name != NONE {
                        rec.name = was.rec.name;
                    }
                    if was.rec.device != NONE {
                        rec.device = was.rec.device;
                    }
                    if e.secs.is_none() {
                        rec.secs = (time as u32).saturating_sub(was.start);
                    }
                    // Without accounting the kernel reports no counts when it ends; keep the last ones listed.
                    if rec.bytes_out == 0 && rec.bytes_in == 0 {
                        rec.bytes_out = was.rec.bytes_out;
                        rec.bytes_in = was.rec.bytes_in;
                    }
                }
                self.store.push(rec);
            }
            Event::Other => {}
        }
    }

    /// Drops open connections that a full listing no longer shows: their end was missed.
    fn drop_unlisted(&mut self, time: u64) {
        self.open.retain(|_, o| o.listed + 5 >= time as u32);
    }

    #[cfg(test)]
    pub fn open_count(&self) -> usize {
        self.open.len()
    }

    fn flow(&self, r: &Rec, open: bool) -> Flow {
        let name = self.store.strings.get(r.name);
        Flow {
            end: r.end,
            secs: r.secs,
            open,
            device: self.store.strings.get(r.device).map(str::to_string),
            local: address(r.local).to_string(),
            remote: address(r.remote).to_string(),
            port: r.port,
            proto: r.proto,
            dir: dir_name(r.dir),
            network: self.store.strings.get(r.network).map(str::to_string),
            name: name.map(str::to_string),
            site: name.map(|n| site_of(n).to_string()),
            country: (r.country != [0, 0]).then(|| String::from_utf8_lossy(&r.country).into_owned()),
            owner: (r.owner != 0).then_some(r.owner),
            owner_name: self.geo.owner(r.owner).map(str::to_string),
            bytes_out: r.bytes_out,
            bytes_in: r.bytes_in,
        }
    }

    /// Answers a question about a span of the history.
    pub fn ask(&self, q: &Query, time: u64) -> Summary {
        let to = if q.to == 0 { time as u32 } else { q.to };
        let from = q.from.min(to);
        let step = bucket_secs(to - from);
        let strings = &self.store.strings;
        // Each filter as the numbers to compare with, worked out once.
        let device: Option<Result<u32, u128>> = (!q.device.is_empty()).then(|| match crate::devices::normalise_mac(&q.device) {
            Some(mac) => Ok(strings.find(&mac).unwrap_or(NONE - 1)),
            None => Err(q.device.parse::<IpAddr>().map(key).unwrap_or(u128::MAX)),
        });
        let network = (!q.network.is_empty()).then(|| strings.find(&q.network).unwrap_or(NONE - 1));
        let country: Option<[u8; 2]> = (q.country.len() == 2).then(|| q.country.to_ascii_uppercase().as_bytes().try_into().unwrap_or([0, 0]));
        let owner: Option<u32> = (!q.owner.is_empty()).then(|| q.owner.parse().unwrap_or(u32::MAX));
        let dir = match q.dir.as_str() {
            "out" => Some(OUT),
            "in" => Some(IN),
            "local" => Some(LOCAL),
            _ => None,
        };
        let wanted_site = q.site.trim().to_ascii_lowercase();
        let named: Option<HashSet<u32>> = (!wanted_site.is_empty()).then(|| strings.list.iter().enumerate().filter(|(_, s)| s.contains(&wanted_site)).map(|(i, _)| i as u32).collect());
        let matches = |r: &Rec| {
            device.is_none_or(|d| match d {
                Ok(mac) => r.device == mac,
                Err(ip) => r.local == ip,
            }) && network.is_none_or(|n| r.network == n)
                && country.is_none_or(|c| r.country == c)
                && owner.is_none_or(|o| r.owner == o)
                && dir.is_none_or(|d| r.dir == d)
                && named.as_ref().is_none_or(|set| set.contains(&r.name))
        };

        let mut s = Summary { from, to, bucket_secs: step, ..Default::default() };
        let first = from / step * step;
        s.timeline = (0..=(to - first) / step).map(|i| Bucket { time: first + i * step, ..Default::default() }).collect();
        // Sites are counted by the number of their name; names of one site are folded together at the end.
        let (mut devices, mut countries, mut names, mut owners) = (HashMap::<(u32, u128), (u64, u64, u64)>::new(), HashMap::<[u8; 2], (u64, u64, u64)>::new(), HashMap::<u32, (u64, u64, u64)>::new(), HashMap::<u32, (u64, u64, u64)>::new());
        let limit = if q.limit == 0 { 200 } else { q.limit.min(MAX_FLOWS) };
        let mut count = |r: &Rec, s: &mut Summary| {
            s.connections += 1;
            s.bytes_out += r.bytes_out;
            s.bytes_in += r.bytes_in;
            if let Some(b) = s.timeline.get_mut(((r.end.max(first) - first) / step) as usize) {
                b.connections += 1;
                b.bytes_out += r.bytes_out;
                b.bytes_in += r.bytes_in;
            }
            let add = |t: &mut (u64, u64, u64)| {
                t.0 += 1;
                t.1 += r.bytes_out;
                t.2 += r.bytes_in;
            };
            // A machine is its hardware address where that is known, else its address.
            add(devices.entry((r.device, if r.device == NONE { r.local } else { 0 })).or_default());
            if r.dir != LOCAL {
                add(countries.entry(r.country).or_default());
                add(owners.entry(r.owner).or_default());
                if r.name == NONE {
                    s.unnamed += 1;
                } else {
                    add(names.entry(r.name).or_default());
                }
            }
        };

        // Open connections first: they are the newest, and they end "now".
        if to as u64 + 60 >= time {
            let mut open: Vec<Rec> = self.open.values().filter(|o| o.start <= to).map(|o| Rec { end: time as u32, secs: (time as u32).saturating_sub(o.start), ..o.rec }).filter(|r| matches(r)).collect();
            open.sort_by_key(|r| std::cmp::Reverse(r.bytes_out + r.bytes_in));
            s.open = open.len() as u64;
            for r in &open {
                count(r, &mut s);
            }
            s.flows.extend(open.iter().take(limit).map(|r| self.flow(r, true)));
        }
        let recs = &self.store.recs;
        let (start, stop) = (recs.partition_point(|r| r.end < from), recs.partition_point(|r| r.end <= to));
        for i in (start..stop).rev() {
            let r = &recs[i];
            if !matches(r) {
                continue;
            }
            count(r, &mut s);
            if s.flows.len() < limit {
                s.flows.push(self.flow(r, false));
            }
        }

        s.devices = tops(devices, |(mac, ip)| match strings.get(mac) {
            Some(mac) => Some((mac.to_string(), None)),
            None => Some((address(ip).to_string(), None)),
        });
        s.countries = tops(countries, |c| Some((if c == [0, 0] { String::new() } else { String::from_utf8_lossy(&c).into_owned() }, None)));
        s.owners = tops(owners, |n| Some((if n == 0 { String::new() } else { n.to_string() }, self.geo.owner(n).map(str::to_string))));
        let mut sites: HashMap<&str, (u64, u64, u64)> = HashMap::new();
        for (n, t) in names {
            let total = sites.entry(site_of(strings.get(n).unwrap_or(""))).or_default();
            *total = (total.0 + t.0, total.1 + t.1, total.2 + t.2);
        }
        let mut sites: Vec<Top> = sites.into_iter().map(|(site, (connections, bytes_out, bytes_in))| Top { key: site.to_string(), label: None, connections, bytes_out, bytes_in }).collect();
        sites.sort_by(|a, b| (b.bytes_out + b.bytes_in, b.connections, &a.key).cmp(&(a.bytes_out + a.bytes_in, a.connections, &b.key)));
        sites.truncate(TOP);
        s.sites = sites;
        s
    }

    pub fn status(&self, cfg: &Config) -> serde_json::Value {
        let (countries, networks) = self.geo.sizes();
        serde_json::json!({
            "enabled": cfg.traffic.enabled,
            "collecting": self.collecting,
            "problem": self.problem,
            "connections": self.store.recs.len(),
            "open": self.open.len(),
            "oldest": self.store.recs.front().map(|r| r.end),
            "newest": self.store.recs.back().map(|r| r.end),
            "memoryBytes": self.store.memory(),
            "roomFor": self.store.room,
            "days": cfg.traffic.days,
            "events": self.events,
            "unread": self.unread,
            "names": self.names.len(),
            "geo": { "loaded": self.geo.loaded(), "month": self.geo.meta.month, "updated": self.geo.meta.updated, "error": self.geo.meta.error, "countries": countries, "networks": networks },
        })
    }
}

// ---- the collector ------------------------------------------------------------------

/// The firewall's reports, for as long as connections are being recorded.
pub struct Reports(std::process::Child);

impl Reports {
    /// Starts `conntrack -E` and hands each line to the history.
    fn start(state: &Arc<Mutex<State>>) -> std::io::Result<Self> {
        // A large buffer: reports arrive in bursts, and one that does not fit is lost.
        let mut child = std::process::Command::new("conntrack")
            .args(["-E", "-e", "NEW,DESTROY", "-b", "8388608"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let lines = std::io::BufReader::new(child.stdout.take().ok_or_else(|| std::io::Error::other("no output"))?);
        let state = state.clone();
        std::thread::spawn(move || {
            // Ends when the program is stopped and its output closes.
            for line in lines.lines().map_while(Result::ok) {
                let entry = parse_conntrack(&line);
                let mut s = state.lock().unwrap();
                match entry {
                    Some(e) => s.event(&e, now()),
                    None => s.unread += 1,
                }
            }
            state.lock().unwrap().collecting = false;
        });
        Ok(Self(child))
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The history and the program feeding it.
#[derive(Default)]
pub struct Traffic {
    pub state: Arc<Mutex<State>>,
    reports: Mutex<Option<Reports>>,
    /// Set while the tables of countries and companies are being downloaded.
    fetching: Arc<std::sync::atomic::AtomicBool>,
}

impl Traffic {
    /// Keeps the collector in step with the configuration and does the
    /// chores: who has which address, the DNS log, writing to disk. Called
    /// every couple of seconds.
    pub fn tick(&self, sys: &Sys, cfg: &Config) {
        let time = now();
        let want = cfg.traffic.enabled && sys.exec;
        {
            let mut s = self.state.lock().unwrap();
            if !s.loaded {
                // History from before a restart is there to be looked at whether or not more is being recorded.
                s.store = Store::load(sys, cfg.traffic.days, cfg.traffic.memory_mb, time);
                s.geo = geo::Geo::load(sys);
                s.loaded = true;
            }
            s.enabled = cfg.traffic.enabled;
            s.days = cfg.traffic.days;
            s.store.room = Store::with_room(cfg.traffic.memory_mb).room;
        }
        let mut reports = self.reports.lock().unwrap();
        if !want {
            if reports.take().is_some() {
                let mut s = self.state.lock().unwrap();
                s.collecting = false;
                s.open.clear();
                let _ = s.store.flush(sys);
            }
            return;
        }
        let running = self.state.lock().unwrap().collecting && reports.is_some();
        if !running {
            *reports = None;
            // Count bytes and keep time for every connection from now on.
            for setting in ["net.netfilter.nf_conntrack_acct=1", "net.netfilter.nf_conntrack_timestamp=1"] {
                sys.run("sysctl", &["-q", "-w", setting]);
            }
            let started = if sys.has("conntrack") { Reports::start(&self.state).map_err(|e| format!("conntrack could not be started: {e}")) } else { Err("The program conntrack is not installed, so connections cannot be recorded.".to_string()) };
            let mut s = self.state.lock().unwrap();
            match started {
                Ok(r) => {
                    *reports = Some(r);
                    s.collecting = true;
                    s.problem = None;
                    s.listed_at = 0; // pick up what is already open
                }
                Err(e) => s.problem = Some(e),
            }
        }
        drop(reports);

        // The slower chores. Commands are run without holding the history, which the reports are waiting to add to.
        let due = |last: u64, every: u64| time.saturating_sub(last) >= every;
        let (addresses, machines, list, fetch) = {
            let s = self.state.lock().unwrap();
            (due(s.looked.addresses, 30), due(s.looked.machines, 10), s.listed_at == 0, due(s.looked.geo, 3600) && geo::stale(&s.geo.meta, s.geo.loaded(), time))
        };
        let addresses = addresses.then(|| parse_addresses(&sys.run("ip", &["-json", "addr"]).stdout));
        let machines = machines.then(|| parse_machines(&sys.run("ip", &["-json", "neigh", "show"]).stdout));
        let listing = list.then(|| sys.run("conntrack", &["-L"]).stdout);
        let mut s = self.state.lock().unwrap();
        s.names.poll(sys, time);
        if let Some(a) = addresses {
            s.locals = Locals::new(cfg, &a);
            s.looked.addresses = time;
        }
        if let Some(m) = machines {
            let known: Vec<(u128, u32)> = m.iter().map(|(ip, mac)| (key(*ip), s.store.strings.number(mac))).collect();
            s.machines = known.into_iter().collect();
            s.looked.machines = time;
        }
        if let Some(text) = listing {
            s.listing(&text, time);
        }
        if due(s.looked.flushed, 15) {
            if let Err(e) = s.store.flush(sys) {
                s.problem = Some(format!("The history could not be written to disk: {e}"));
            }
            s.looked.flushed = time;
        }
        if due(s.looked.forgot, 3600) {
            let days = s.days;
            s.store.forget_old(sys, days, time);
            s.looked.forgot = time;
        }
        if fetch {
            s.looked.geo = time;
            drop(s);
            // A download can take minutes on a bad line. It runs by itself, so
            // that names are still read and the history still written meanwhile.
            use std::sync::atomic::Ordering;
            if !self.fetching.swap(true, Ordering::SeqCst) {
                let (sys, state, fetching) = (sys.clone(), self.state.clone(), self.fetching.clone());
                std::thread::spawn(move || {
                    let meta = geo::refresh(&sys);
                    let fresh = meta.error.is_none().then(|| geo::Geo::load(&sys));
                    let mut s = state.lock().unwrap();
                    match fresh {
                        Some(geo) => s.geo = geo,
                        None => s.geo.meta = meta,
                    }
                    fetching.store(false, Ordering::SeqCst);
                });
            }
        }
    }

    /// Brings the byte counts of open connections up to date, at most every few seconds.
    pub fn refresh_open(&self, sys: &Sys) {
        let time = now();
        {
            let s = self.state.lock().unwrap();
            if !s.collecting || time.saturating_sub(s.listed_at) < 10 {
                return;
            }
        }
        let text = sys.run("conntrack", &["-L"]).stdout;
        self.state.lock().unwrap().listing(&text, time);
    }
}

impl State {
    /// Takes a whole `conntrack -L`: counts for what is open, and what is no longer there.
    pub fn listing(&mut self, text: &str, time: u64) {
        let mut any = false;
        for e in text.lines().filter_map(parse_conntrack) {
            any = true;
            self.event(&Entry { event: Event::Listed, ..e }, time);
        }
        if any {
            self.drop_unlisted(time);
        }
        self.listed_at = time;
    }
}

// ---- demo ---------------------------------------------------------------------------

/// Invented history for demo mode: the demo's machines, a week of visits to
/// made-up sites, and a few more every tick.
pub fn demo_tick(state: &Mutex<State>, cfg: &Config, leases: &[crate::telemetry::Lease]) {
    // Name, address, country, network number, company, port, typical bytes received.
    const SITES: &[(&str, &str, &str, u32, &str, u16, u64)] = &[
        ("www.videos.example", "198.51.100.10", "US", 64500, "Example Streaming Inc.", 443, 40_000_000),
        ("cdn.videos.example", "198.51.100.44", "US", 64500, "Example Streaming Inc.", 443, 180_000_000),
        ("mail.post.example", "203.0.113.25", "DE", 64501, "Postfach GmbH", 993, 300_000),
        ("api.weather.example", "203.0.113.80", "NL", 64502, "Cloud Hosting B.V.", 443, 20_000),
        ("update.printer.example", "192.0.2.61", "JP", 64503, "Printer Works K.K.", 443, 4_000_000),
        ("telemetry.camera.example.cn", "192.0.2.140", "CN", 64504, "Shenzhen Cloud Co., Ltd.", 8883, 60_000),
        ("push.thermo.example", "192.0.2.201", "IE", 64502, "Cloud Hosting B.V.", 8883, 8_000),
        ("www.news.example.co.uk", "198.51.100.90", "GB", 64505, "News Media Ltd", 443, 2_500_000),
        ("shop.store.example", "198.51.100.130", "US", 64506, "Store Hosting LLC", 443, 1_200_000),
        ("time.clock.example", "203.0.113.123", "SE", 64507, "Time Services AB", 123, 200),
        ("", "198.51.100.222", "RU", 64508, "Transit Networks", 51820, 900_000),
        ("games.play.example", "203.0.113.210", "KR", 64509, "Play Networks Co.", 3478, 9_000_000),
    ];
    let time = now();
    let mut s = state.lock().unwrap();
    s.enabled = true;
    s.collecting = true;
    s.loaded = true;
    s.days = cfg.traffic.days;
    let machines: Vec<(u128, u32, u32)> = leases
        .iter()
        .filter_map(|l| {
            let ip: IpAddr = l.address.parse().ok()?;
            let mac = s.store.strings.number(&l.mac);
            let network = l.zone.as_ref().map_or(NONE, |z| s.store.strings.number(z));
            Some((key(ip), mac, network))
        })
        .collect();
    if machines.is_empty() {
        return;
    }
    if !s.geo.loaded() {
        s.geo.read_countries(&SITES.iter().map(|x| format!("{0},{0},{1}\n", x.1, x.2)).collect::<String>());
        s.geo.read_networks(&SITES.iter().map(|x| format!("{0},{0},{1},\"{2}\"\n", x.1, x.3, x.4)).collect::<String>());
        s.geo.meta = geo::Meta { month: Some(geo::months(time)[0].clone()), updated: Some(time), ..Default::default() };
    }
    let make = |s: &mut State, seed: u64, end: u32| {
        // A small generator: the same history every time the demo starts.
        let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut next = |n: u64| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) % n.max(1)
        };
        let (local, device, network) = machines[next(machines.len() as u64) as usize];
        // Each machine has its own habits: some sites far more than others.
        let site = &SITES[((next(SITES.len() as u64) + (device as u64 % 5) * next(2)) % SITES.len() as u64) as usize];
        let remote = key(site.1.parse().unwrap());
        let bytes_in = site.6 / 4 + next(site.6.max(4));
        let rec = Rec {
            end,
            secs: 5 + next(900) as u32,
            local,
            remote,
            bytes_out: bytes_in / (8 + next(30)) + 600,
            bytes_in,
            device,
            name: if site.0.is_empty() { NONE } else { s.store.strings.number(site.0) },
            network,
            owner: s.geo.network(remote),
            port: site.5,
            country: s.geo.country(remote),
            proto: if matches!(site.5, 123 | 3478 | 51820) { 17 } else { 6 },
            dir: OUT,
        };
        s.store.recs.push_back(rec);
    };
    if s.store.recs.is_empty() {
        s.store.room = Store::with_room(cfg.traffic.memory_mb).room;
        let start = (time as u32).saturating_sub(7 * 86_400);
        for i in 0..6000u32 {
            // Busier in the evening than at night.
            let at = start + i * (7 * 86_400 / 6000);
            if (at / 3600 + 5) % 24 < 6 && i % 4 != 0 {
                continue;
            }
            make(&mut s, u64::from(i), at);
        }
    } else if time % 6 < 2 {
        make(&mut s, time, time as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ip: &str) -> u128 {
        key(ip.parse().unwrap())
    }

    /// A router with a LAN, an IoT network and a WAN, as the demo configuration has them.
    fn locals(recorded: &[&str]) -> (Config, Locals) {
        let mut cfg = Config::demo();
        cfg.traffic.enabled = true;
        cfg.traffic.networks = recorded.iter().map(|s| s.to_string()).collect();
        let zones = cfg.zones();
        let lan = zones.iter().find(|z| z.name == "LAN").unwrap();
        let wan = zones.iter().find(|z| z.kind == ZoneKind::Wan).unwrap();
        let addresses = vec![(wan.ifname.clone(), "203.0.113.7".parse().unwrap(), 24), (lan.ifname.clone(), "2001:db8:1:10::1".parse().unwrap(), 64), (lan.ifname.clone(), "fe80::1".parse().unwrap(), 64), (wan.ifname.clone(), "2001:db8:ffff::2".parse().unwrap(), 64)];
        let l = Locals::new(&cfg, &addresses);
        (cfg, l)
    }

    fn lan_address(cfg: &Config, host: u8) -> String {
        let c = cfg.zones().into_iter().find(|z| z.name == "LAN").unwrap().cidr.unwrap();
        Ipv4Addr::from(u32::from(c.network()) + u32::from(host)).to_string()
    }

    #[test]
    fn the_firewalls_reports_are_read_in_every_form_they_come_in() {
        let ended = parse_conntrack("[DESTROY] tcp      6 src=192.168.10.30 dst=142.250.72.14 sport=51234 dport=443 packets=12 bytes=1823 src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234 packets=10 bytes=5231 [ASSURED] delta-time=12").unwrap();
        assert_eq!((ended.event, ended.proto, ended.secs), (Event::Destroy, 6, Some(12)));
        assert_eq!(ended.orig, Tuple { src: "192.168.10.30".parse().unwrap(), dst: "142.250.72.14".parse().unwrap(), sport: 51234, dport: 443, bytes: 1823 });
        assert_eq!(ended.reply, Tuple { src: "142.250.72.14".parse().unwrap(), dst: "203.0.113.7".parse().unwrap(), sport: 443, dport: 51234, bytes: 5231 });
        // A beginning has a timeout and a state in front, no counts yet, and may be unanswered.
        let began = parse_conntrack("    [NEW] tcp      6 120 SYN_SENT src=192.168.10.30 dst=142.250.72.14 sport=51234 dport=443 [UNREPLIED] src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234").unwrap();
        assert_eq!((began.event, began.proto, began.secs, began.orig.bytes, began.reply.sport), (Event::New, 6, None, 0, 443));
        // With a timestamp and the address family in front, over IPv6, without ports.
        let v6 = parse_conntrack("[1766000000.123456]\t[DESTROY] ipv6     10 udp      17 src=2001:db8:1:10::30 dst=2606:4700::1111 sport=40000 dport=443 packets=3 bytes=3600 src=2606:4700::1111 dst=2001:db8:1:10::30 sport=443 dport=40000 packets=4 bytes=9000").unwrap();
        assert_eq!((v6.event, v6.proto, v6.orig.dport, v6.orig.bytes, v6.reply.bytes), (Event::Destroy, 17, 443, 3600, 9000));
        let ping = parse_conntrack("[DESTROY] icmp     1 src=192.168.10.30 dst=1.1.1.1 type=8 code=0 id=77 packets=1 bytes=84 src=1.1.1.1 dst=203.0.113.7 type=0 code=0 id=77 packets=1 bytes=84").unwrap();
        assert_eq!((ping.proto, ping.orig.sport, ping.orig.dport), (1, 77, 0));
        // A line of the full list has no event in front, a timeout and a state, and may carry more words.
        let listed = parse_conntrack("tcp      6 431999 ESTABLISHED src=192.168.10.30 dst=17.57.144.1 sport=49999 dport=5223 packets=9 bytes=900 src=17.57.144.1 dst=203.0.113.7 sport=5223 dport=49999 packets=7 bytes=2100 [ASSURED] mark=0 delta-time=86400 use=1").unwrap();
        assert_eq!((listed.event, listed.secs, listed.orig.dport, listed.reply.bytes), (Event::Listed, Some(86400), 5223, 2100));
        assert_eq!(parse_conntrack("[UPDATE] tcp      6 60 SYN_RECV src=1.2.3.4 dst=5.6.7.8 sport=1 dport=2 src=5.6.7.8 dst=1.2.3.4 sport=2 dport=1").unwrap().event, Event::Other);
        for junk in ["", "conntrack v1.4.8 (conntrack-tools): 12 flow entries have been shown.", "[DESTROY] tcp 6 src=1.2.3.4 dst=5.6.7.8 sport=1 dport=2", "[NEW] tcp x src=1.2.3.4 dst=5.6.7.8 src=5.6.7.8 dst=1.2.3.4"] {
            assert_eq!(parse_conntrack(junk), None, "{junk}");
        }
    }

    fn entry(orig: (&str, &str, u16), reply_src: &str, bytes: (u64, u64)) -> Entry {
        let (src, dst): (IpAddr, IpAddr) = (orig.0.parse().unwrap(), orig.1.parse().unwrap());
        Entry { event: Event::Destroy, proto: 6, orig: Tuple { src, dst, sport: 40000, dport: orig.2, bytes: bytes.0 }, reply: Tuple { src: reply_src.parse().unwrap(), dst: src, sport: orig.2, dport: 40000, bytes: bytes.1 }, secs: Some(9) }
    }

    #[test]
    fn a_connection_is_told_from_the_local_machines_side() {
        let (cfg, l) = locals(&[]);
        let pc = lan_address(&cfg, 30);
        let router = lan_address(&cfg, 1);
        let iot = cfg.zones().into_iter().find(|z| z.kind != ZoneKind::Wan && z.name != "LAN" && z.cidr.is_some()).unwrap();
        let thing = Ipv4Addr::from(u32::from(iot.cidr.unwrap().network()) + 50).to_string();

        // Out to the internet: sent is what the machine sent.
        let out = classify(&entry((&pc, "142.250.72.14", 443), "142.250.72.14", (1000, 9000)), &l).unwrap();
        assert_eq!((out.dir, out.local, out.remote, out.port, out.network.as_deref(), out.bytes_out, out.bytes_in), (OUT, at(&pc), at("142.250.72.14"), 443, Some("LAN"), 1000, 9000));
        // Over IPv6 the machine's own address is in the prefix its network has.
        let out6 = classify(&entry(("2001:db8:1:10::30", "2606:4700::1111", 443), "2606:4700::1111", (1, 2)), &l).unwrap();
        assert_eq!((out6.dir, out6.network.as_deref()), (OUT, Some("LAN")));
        // In from the internet, let through to a machine: the roles and the counts swap.
        let inward = classify(&entry(("198.51.100.9", "203.0.113.7", 8443), &pc, (700, 5000)), &l).unwrap();
        assert_eq!((inward.dir, inward.local, inward.remote, inward.port, inward.bytes_out, inward.bytes_in), (IN, at(&pc), at("198.51.100.9"), 8443, 5000, 700));
        let in6 = classify(&entry(("2001:db8:9::9", "2001:db8:1:10::30", 22), "2001:db8:1:10::30", (1, 2)), &l).unwrap();
        assert_eq!((in6.dir, in6.local), (IN, at("2001:db8:1:10::30")));
        // Between two local networks.
        let across = classify(&entry((&pc, &thing, 80), &thing, (10, 20)), &l).unwrap();
        assert_eq!((across.dir, across.remote, across.network.as_deref()), (LOCAL, at(&thing), Some("LAN")));
        // The router's own connections have no network.
        let own = classify(&entry(("203.0.113.7", "151.101.2.132", 443), "151.101.2.132", (5, 6)), &l).unwrap();
        assert_eq!((own.dir, own.local, own.network), (OUT, at("203.0.113.7"), None));
        // A question the router answered itself is not a connection to anywhere; one it sent on elsewhere is.
        assert_eq!(classify(&entry((&pc, &router, 53), &router, (1, 1)), &l), None);
        let sent_on = classify(&entry((&pc, &router, 8080), "198.51.100.77", (1, 1)), &l).unwrap();
        assert_eq!((sent_on.dir, sent_on.remote), (OUT, at("198.51.100.77")));
        // Not recorded: within one network, to the router from outside, broadcasts, the router to its own networks.
        assert_eq!(classify(&entry((&pc, &lan_address(&cfg, 31), 445), &lan_address(&cfg, 31), (1, 1)), &l), None);
        assert_eq!(classify(&entry(("198.51.100.9", "203.0.113.7", 22), "203.0.113.7", (1, 1)), &l), None);
        assert_eq!(classify(&entry((&pc, "224.0.0.251", 5353), "224.0.0.251", (1, 1)), &l), None);
        assert_eq!(classify(&entry((&pc, "255.255.255.255", 67), "255.255.255.255", (1, 1)), &l), None);
        assert_eq!(classify(&entry(("fe80::5", "2606:4700::1111", 443), "2606:4700::1111", (1, 1)), &l), None);
        assert_eq!(classify(&entry((&router, &pc, 80), &pc, (1, 1)), &l), None);

        // With only some networks recorded, the others' machines are left alone, in both directions.
        let (_, only_iot) = locals(&[&iot.name]);
        assert_eq!(classify(&entry((&pc, "142.250.72.14", 443), "142.250.72.14", (1, 1)), &only_iot), None);
        assert_eq!(classify(&entry(("198.51.100.9", "203.0.113.7", 8443), &pc, (1, 1)), &only_iot), None);
        assert_eq!(classify(&entry((&thing, "142.250.72.14", 443), "142.250.72.14", (1, 1)), &only_iot).unwrap().network.as_deref(), Some(iot.name.as_str()));
    }

    #[test]
    fn addresses_and_neighbours_are_read_from_ip() {
        let addresses = parse_addresses(r#"[{"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8}]},{"ifname":"enp1s0f1","addr_info":[{"family":"inet","local":"192.168.10.1","prefixlen":24},{"family":"inet6","local":"2001:db8:1:10::1","prefixlen":64,"scope":"global"}]},{"ifname":"wg0","addr_info":[]}]"#);
        assert_eq!(addresses, [("lo".to_string(), "127.0.0.1".parse().unwrap(), 8), ("enp1s0f1".to_string(), "192.168.10.1".parse().unwrap(), 24), ("enp1s0f1".to_string(), "2001:db8:1:10::1".parse().unwrap(), 64)]);
        let machines = parse_machines(r#"[{"dst":"192.168.10.30","dev":"enp1s0f1","lladdr":"AA:BB:CC:00:11:22","state":["REACHABLE"]},{"dst":"2001:db8:1:10::30","dev":"enp1s0f1","lladdr":"aa:bb:cc:00:11:22","state":["STALE"]},{"dst":"192.168.10.99","dev":"enp1s0f1","state":["FAILED"]}]"#);
        assert_eq!(machines, [("192.168.10.30".parse().unwrap(), "aa:bb:cc:00:11:22".to_string()), ("2001:db8:1:10::30".parse().unwrap(), "aa:bb:cc:00:11:22".to_string())]);
        assert!(parse_addresses("nonsense").is_empty() && parse_machines("").is_empty());
    }

    #[test]
    fn a_machine_gets_the_name_it_asked_for() {
        let mut names = Names::default();
        let log = [
            "Dec 29 12:00:01 dnsmasq[812]: 101 192.168.10.30/51000 query[A] www.Example.com from 192.168.10.30",
            "Dec 29 12:00:01 dnsmasq[812]: 102 192.168.10.31/40000 query[A] other.example.net from 192.168.10.31",
            "Dec 29 12:00:01 dnsmasq[812]: 101 192.168.10.30/51000 forwarded www.example.com to 127.0.0.1#5335",
            "Dec 29 12:00:01 dnsmasq[812]: 101 192.168.10.30/51000 reply www.example.com is <CNAME>",
            "Dec 29 12:00:01 dnsmasq[812]: 102 192.168.10.31/40000 reply other.example.net is 203.0.113.9",
            "Dec 29 12:00:01 dnsmasq[812]: 101 192.168.10.30/51000 reply e1.cdn.example.org is 203.0.113.9",
            "Dec 29 12:00:01 dnsmasq[812]: 101 192.168.10.30/51000 reply e1.cdn.example.org is 2001:db8:c::9",
            "Dec 29 12:00:02 dnsmasq[812]: 103 192.168.10.30/51001 query[A] ads.example from 192.168.10.30",
            "Dec 29 12:00:02 dnsmasq[812]: 103 192.168.10.30/51001 config ads.example is 0.0.0.0",
            "Dec 29 12:00:02 dnsmasq[812]: 104 192.168.10.30/51002 query[PTR] 9.113.0.203.in-addr.arpa from 192.168.10.30",
            "Dec 29 12:00:02 dnsmasq[812]: 104 192.168.10.30/51002 reply 203.0.113.9 is other.example.net",
            "Dec 29 12:00:03 dnsmasq[812]: 105 192.168.10.30/51003 query[A] gone.example from 192.168.10.30",
            "Dec 29 12:00:03 dnsmasq[812]: 105 192.168.10.30/51003 reply gone.example is NXDOMAIN",
            "Dec 29 12:00:04 dnsmasq[812]: reply plain.example is 198.51.100.4",
            "Dec 29 12:00:04 dnsmasq-dhcp[812]: DHCPACK(enp1s0f1) 192.168.10.30 aa:bb:cc:00:11:22 laptop",
        ];
        for line in log {
            names.feed(line, 1000);
        }
        // Two machines were given the same address for different names: each keeps its own.
        assert_eq!(names.lookup(at("192.168.10.30"), at("203.0.113.9"), 1001), Some("www.example.com"));
        assert_eq!(names.lookup(at("192.168.10.31"), at("203.0.113.9"), 1001), Some("other.example.net"));
        assert_eq!(names.lookup(at("192.168.10.30"), at("2001:db8:c::9"), 1001), Some("www.example.com"));
        // A machine that never asked gets what another was told; the plain log form gives the name in the answer.
        assert!(names.lookup(at("192.168.10.77"), at("203.0.113.9"), 1001).is_some());
        assert_eq!(names.lookup(at("192.168.10.30"), at("198.51.100.4"), 1001), Some("plain.example"));
        assert_eq!(names.lookup(at("192.168.10.30"), at("0.0.0.0"), 1001), None);
        assert_eq!(names.lookup(at("192.168.10.30"), at("9.9.9.9"), 1001), None);
        // After two days a name says nothing about what an address is now.
        assert_eq!(names.lookup(at("192.168.10.30"), at("203.0.113.9"), 1000 + NAME_KEEP_SECS + 1), None);
    }

    #[test]
    fn a_site_is_the_registered_part_of_a_name() {
        assert_eq!(["www.example.com", "a.b.cdn.example.com", "example.com", "localhost", "www.bbc.co.uk", "shop.example.com.au", "x.y.z.example.co.jp", "example.co.uk", "telemetry.camera.example.cn", "api.example.io"].map(site_of), ["example.com", "example.com", "example.com", "localhost", "bbc.co.uk", "example.com.au", "example.co.jp", "example.co.uk", "example.cn", "example.io"]);
    }

    fn state() -> (Config, State) {
        let (cfg, l) = locals(&[]);
        let mut s = State { locals: l, ..Default::default() };
        s.store.room = 1000;
        s.geo.read_countries("142.250.0.0,142.250.255.255,US\n17.0.0.0,17.255.255.255,US\n203.0.113.0,203.0.113.255,DE\n192.0.2.0,192.0.2.255,CN\n");
        s.geo.read_networks("142.250.0.0,142.250.255.255,15169,Google LLC\n192.0.2.0,192.0.2.255,64504,\"Shenzhen Cloud Co., Ltd.\"\n");
        (cfg, s)
    }

    #[test]
    fn a_connection_is_recorded_when_it_ends_with_what_was_known_when_it_began() {
        let (cfg, mut s) = state();
        let (pc, cam) = (lan_address(&cfg, 30), lan_address(&cfg, 40));
        let mac = s.store.strings.number("aa:bb:cc:00:11:22");
        s.machines.insert(at(&pc), mac);
        s.names.feed(&format!("Dec 29 12:00:01 dnsmasq[1]: 7 {pc}/5000 query[A] www.google.com from {pc}"), 5000);
        s.names.feed(&format!("Dec 29 12:00:01 dnsmasq[1]: 7 {pc}/5000 reply www.google.com is 142.250.72.14"), 5000);

        let began = parse_conntrack(&format!("[NEW] tcp 6 120 SYN_SENT src={pc} dst=142.250.72.14 sport=51234 dport=443 [UNREPLIED] src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234")).unwrap();
        s.event(&began, 5001);
        assert_eq!((s.open_count(), s.store.recs.len()), (1, 0));
        // While open it is part of any answer that reaches up to now, and counted as open.
        let now_open = s.ask(&Query { from: 4000, ..Default::default() }, 5030);
        assert_eq!((now_open.connections, now_open.open, now_open.flows[0].open, now_open.flows[0].secs, now_open.flows[0].name.as_deref()), (1, 1, true, 29, Some("www.google.com")));
        // A listing brings its counts; one that no longer shows it means its end was missed.
        s.listing(&format!("tcp 6 300 ESTABLISHED src={pc} dst=142.250.72.14 sport=51234 dport=443 packets=5 bytes=700 src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234 packets=6 bytes=4000 [ASSURED] delta-time=40\ntcp 6 300 ESTABLISHED src={cam} dst=192.0.2.140 sport=40001 dport=8883 packets=5 bytes=100 src=192.0.2.140 dst=203.0.113.7 sport=8883 dport=40001 packets=6 bytes=50 [ASSURED] delta-time=7200"), 5041);
        assert_eq!(s.open_count(), 2, "a connection that was open before recording began is picked up from the list");
        assert_eq!(s.ask(&Query { from: 4000, ..Default::default() }, 5042).bytes_in, 4050);

        // The name has long been forgotten by the time it ends: what was known at the start is kept.
        let ended = parse_conntrack(&format!("[DESTROY] tcp 6 src={pc} dst=142.250.72.14 sport=51234 dport=443 packets=12 bytes=1823 src=142.250.72.14 dst=203.0.113.7 sport=443 dport=51234 packets=10 bytes=5231 [ASSURED] delta-time=95")).unwrap();
        s.names = Names::default();
        s.event(&ended, 5096);
        assert_eq!((s.open_count(), s.store.recs.len()), (1, 1));
        let r = s.store.recs[0];
        assert_eq!((r.end, r.secs, r.bytes_out, r.bytes_in, r.port, r.proto, r.dir, r.country, r.owner), (5096, 95, 1823, 5231, 443, 6, OUT, *b"US", 15169));
        assert_eq!((s.store.strings.get(r.device), s.store.strings.get(r.name), s.store.strings.get(r.network)), (Some("aa:bb:cc:00:11:22"), Some("www.google.com"), Some("LAN")));
        // An end with no beginning seen is recorded all the same; one that is nobody's business is not.
        s.event(&parse_conntrack(&format!("[DESTROY] udp 17 src={cam} dst=192.0.2.141 sport=40000 dport=123 packets=1 bytes=76 src=192.0.2.141 dst=203.0.113.7 sport=123 dport=40000 packets=1 bytes=76")).unwrap(), 5100);
        s.event(&parse_conntrack(&format!("[DESTROY] udp 17 src={pc} dst=224.0.0.251 sport=5353 dport=5353 packets=1 bytes=76 src=224.0.0.251 dst={pc} sport=5353 dport=5353 packets=0 bytes=0")).unwrap(), 5100);
        assert_eq!(s.store.recs.len(), 2);
        // A later listing without the camera's connection drops it from what is open.
        s.listing(&format!("tcp 6 300 ESTABLISHED src={pc} dst=17.57.144.1 sport=49999 dport=5223 packets=9 bytes=900 src=17.57.144.1 dst=203.0.113.7 sport=5223 dport=49999 packets=7 bytes=2100 [ASSURED] delta-time=10"), 5200);
        assert_eq!(s.open_count(), 1);
    }

    #[allow(clippy::too_many_arguments)]
    fn rec(s: &mut State, end: u32, local: &str, mac: Option<&str>, name: Option<&str>, remote: &str, bytes: (u64, u64), dir: u8) -> Rec {
        let remote = at(remote);
        Rec {
            end,
            secs: 10,
            local: at(local),
            remote,
            bytes_out: bytes.0,
            bytes_in: bytes.1,
            device: mac.map_or(NONE, |m| s.store.strings.number(m)),
            name: name.map_or(NONE, |n| s.store.strings.number(n)),
            network: s.store.strings.number(if local.starts_with("192.168.10.") { "LAN" } else { "IoT" }),
            owner: s.geo.network(remote),
            port: 443,
            country: s.geo.country(remote),
            proto: 6,
            dir,
        }
    }

    fn history() -> State {
        let (_, mut s) = state();
        // When it ended, the machine's address and hardware address, the name, the far end, bytes sent and received, the direction.
        type Row<'a> = (u32, &'a str, Option<&'a str>, Option<&'a str>, &'a str, (u64, u64), u8);
        let rows: Vec<Row> = vec![
            (10_000, "192.168.10.30", Some("aa:bb:cc:00:00:30"), Some("www.google.com"), "142.250.72.14", (1000, 9000), OUT),
            (10_100, "192.168.10.30", Some("aa:bb:cc:00:00:30"), Some("mail.google.com"), "142.250.72.19", (500, 2500), OUT),
            (10_200, "192.168.20.40", Some("aa:bb:cc:00:00:40"), Some("telemetry.camera.example.cn"), "192.0.2.140", (50_000, 200), OUT),
            (10_300, "192.168.20.40", Some("aa:bb:cc:00:00:40"), None, "192.0.2.141", (700, 100), OUT),
            (13_700, "192.168.10.31", None, Some("www.post.example.de"), "203.0.113.25", (100, 300), OUT),
            (13_800, "192.168.10.30", Some("aa:bb:cc:00:00:30"), None, "203.0.113.99", (10, 20), IN),
            (13_900, "192.168.10.30", Some("aa:bb:cc:00:00:30"), None, "192.168.20.40", (5, 6), LOCAL),
        ];
        for (end, local, mac, name, remote, bytes, dir) in rows {
            let r = rec(&mut s, end, local, mac, name, remote, bytes, dir);
            s.store.push(r);
        }
        s
    }

    #[test]
    fn questions_are_answered_over_a_span_of_time() {
        let s = history();
        let all = s.ask(&Query { from: 9000, to: 14_000, ..Default::default() }, 99_999);
        assert_eq!((all.connections, all.open, all.bytes_out, all.bytes_in, all.unnamed), (7, 0, 52_315, 12_126, 2));
        // Newest first, with everything a row needs.
        assert_eq!(all.flows.iter().map(|f| f.end).collect::<Vec<_>>(), [13_900, 13_800, 13_700, 10_300, 10_200, 10_100, 10_000]);
        let cam = &all.flows[4];
        assert_eq!((cam.device.as_deref(), cam.local.as_str(), cam.remote.as_str(), cam.dir, cam.network.as_deref()), (Some("aa:bb:cc:00:00:40"), "192.168.20.40", "192.0.2.140", "out", Some("IoT")));
        assert_eq!((cam.name.as_deref(), cam.site.as_deref(), cam.country.as_deref(), cam.owner, cam.owner_name.as_deref()), (Some("telemetry.camera.example.cn"), Some("example.cn"), Some("CN"), Some(64504), Some("Shenzhen Cloud Co., Ltd.")));
        // Machines by what they moved, by hardware address where known.
        assert_eq!(all.devices.iter().map(|t| (t.key.as_str(), t.connections)).collect::<Vec<_>>(), [("aa:bb:cc:00:00:40", 2), ("aa:bb:cc:00:00:30", 4), ("192.168.10.31", 1)]);
        // Countries, sites and companies leave out what stayed between local networks.
        assert_eq!(all.countries.iter().map(|t| (t.key.as_str(), t.connections, t.bytes_out)).collect::<Vec<_>>(), [("CN", 2, 50_700), ("US", 2, 1500), ("DE", 2, 110)]);
        assert_eq!(all.sites.iter().map(|t| (t.key.as_str(), t.connections, t.bytes_in)).collect::<Vec<_>>(), [("example.cn", 1, 200), ("google.com", 2, 11_500), ("example.de", 1, 300)]);
        assert_eq!(all.owners.iter().map(|t| (t.key.as_str(), t.label.as_deref(), t.connections)).collect::<Vec<_>>(), [("64504", Some("Shenzhen Cloud Co., Ltd."), 2), ("15169", Some("Google LLC"), 2), ("", None, 2)]);
        // Over time: steps of five minutes for a span of this length, each connection where it ended.
        assert_eq!(all.bucket_secs, 60);
        assert_eq!(all.timeline.iter().filter(|b| b.connections > 0).map(|b| (b.time, b.connections)).collect::<Vec<_>>(), [(9960, 1), (10_080, 1), (10_200, 1), (10_260, 1), (13_680, 1), (13_800, 1), (13_860, 1)]);
        assert_eq!((all.timeline[0].time, all.timeline.last().unwrap().time), (9000, 13_980));

        let ask = |q: Query| s.ask(&Query { from: 9000, to: 14_000, ..q }, 99_999);
        // A span, a machine by either of its names, a network, a country, a site, a company, a direction.
        assert_eq!(s.ask(&Query { from: 10_050, to: 10_250, ..Default::default() }, 99_999).connections, 2);
        assert_eq!(ask(Query { device: "AA-BB-CC-00-00-40".into(), ..Default::default() }).connections, 2);
        assert_eq!(ask(Query { device: "192.168.10.31".into(), ..Default::default() }).connections, 1);
        assert_eq!(ask(Query { device: "aa:bb:cc:00:00:99".into(), ..Default::default() }).connections, 0);
        assert_eq!(ask(Query { network: "IoT".into(), ..Default::default() }).connections, 2);
        assert_eq!(ask(Query { network: "Nowhere".into(), ..Default::default() }).connections, 0);
        assert_eq!(ask(Query { country: "cn".into(), ..Default::default() }).bytes_out, 50_700);
        assert_eq!(ask(Query { site: "Google".into(), ..Default::default() }).connections, 2);
        assert_eq!(ask(Query { site: "nothing-like-it".into(), ..Default::default() }).connections, 0);
        assert_eq!(ask(Query { owner: "15169".into(), ..Default::default() }).bytes_in, 11_500);
        assert_eq!((ask(Query { dir: "in".into(), ..Default::default() }).connections, ask(Query { dir: "local".into(), ..Default::default() }).connections, ask(Query { dir: "out".into(), ..Default::default() }).connections), (1, 1, 5));
        // Only so many single connections are listed; the totals are of all of them.
        let few = ask(Query { limit: 2, ..Default::default() });
        assert_eq!((few.flows.len(), few.connections), (2, 7));
        assert_eq!([3600, 86_400, 7 * 86_400, 30 * 86_400, 365 * 86_400].map(bucket_secs), [60, 900, 7200, 43_200, 604_800]);
    }

    #[test]
    fn history_is_written_a_day_at_a_time_and_read_back() {
        let dir = std::env::temp_dir().join(format!("lignite-traffic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sys = Sys::new(Some(dir.clone()), false);
        let (_, mut s) = state();
        let day = 86_400;
        // Three days: two connections on the first, one on each of the others.
        let rows = [(20_000 * day + 100, Some("a.example.com")), (20_000 * day + 200, None), (20_001 * day + 5, Some("b.example.org")), (20_002 * day + 9, Some("a.example.com"))];
        for (end, name) in rows {
            let r = rec(&mut s, end, "192.168.10.30", Some("aa:bb:cc:00:00:30"), name, "142.250.72.14", (u64::from(end), 7), OUT);
            s.store.push(r);
        }
        s.store.flush(&sys).unwrap();
        s.store.flush(&sys).unwrap();
        assert_eq!(sys.list(DIR), ["flows-20000.bin", "flows-20001.bin", "flows-20002.bin", "names-20000.txt", "names-20001.txt", "names-20002.txt"]);
        assert_eq!(std::fs::metadata(sys.path(&format!("{DIR}/flows-20000.bin"))).unwrap().len(), 2 * REC_BYTES as u64);
        assert_eq!(sys.read(&format!("{DIR}/names-20000.txt")).unwrap(), "aa:bb:cc:00:00:30\na.example.com\nLAN\n");
        // More for a day already written, after a restart: its names are not written twice.
        let time = u64::from(20_002 * day + 50);
        let mut again = Store::load(&sys, 30, 64, time);
        assert_eq!(again.recs.len(), 4);
        let mut t = State { store: std::mem::take(&mut again), geo: std::mem::take(&mut s.geo), ..Default::default() };
        let r = rec(&mut t, 20_002 * day + 40, "192.168.10.30", Some("aa:bb:cc:00:00:30"), Some("c.example.net"), "142.250.72.14", (1, 1), OUT);
        t.store.push(r);
        t.store.flush(&sys).unwrap();
        assert_eq!(sys.read(&format!("{DIR}/names-20002.txt")).unwrap(), "aa:bb:cc:00:00:30\na.example.com\nLAN\nc.example.net\n");

        let back = Store::load(&sys, 30, 64, time);
        assert_eq!(back.recs.len(), 5);
        let names: Vec<Option<&str>> = back.recs.iter().map(|r| back.strings.get(r.name)).collect();
        assert_eq!(names, [Some("a.example.com"), None, Some("b.example.org"), Some("a.example.com"), Some("c.example.net")]);
        assert!(back.recs.iter().all(|r| back.strings.get(r.device) == Some("aa:bb:cc:00:00:30") && back.strings.get(r.network) == Some("LAN") && r.country == *b"US" && r.owner == 15169 && r.port == 443));
        assert_eq!(back.recs[0].bytes_out, u64::from(20_000 * day + 100));
        // Only the days kept are read, and only as much as there is room for: the newest.
        assert_eq!(Store::load(&sys, 1, 64, time).recs.len(), 3);
        let tight = Store::load_with_room(&sys, 30, 2, time);
        assert_eq!(tight.recs.iter().map(|r| tight.strings.get(r.name)).collect::<Vec<_>>(), [Some("a.example.com"), Some("c.example.net")]);
        // Old days are deleted from disk and memory; clearing deletes everything.
        let mut keep = Store::load(&sys, 30, 64, time);
        keep.forget_old(&sys, 1, time);
        assert_eq!((keep.recs.len(), sys.list(DIR).len()), (3, 4));
        keep.clear(&sys);
        assert_eq!((keep.recs.len(), sys.list(DIR).len()), (0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn when_memory_is_full_the_oldest_make_room() {
        let (_, mut s) = state();
        s.store.room = 3;
        for i in 0..5 {
            let r = rec(&mut s, 1000 + i, "192.168.10.30", None, None, "142.250.72.14", (1, 1), OUT);
            s.store.push(r);
        }
        assert_eq!(s.store.recs.iter().map(|r| r.end).collect::<Vec<_>>(), [1002, 1003, 1004]);
        assert_eq!(Store::with_room(1024).room, 1024 * 1_048_576 / REC_MEMORY);
        assert_eq!(std::mem::size_of::<Rec>(), 80);
    }

    #[test]
    fn the_demo_has_a_week_of_history_for_its_own_machines() {
        let cfg = Config::demo();
        let sys = Sys::new(Some(std::env::temp_dir().join("lignite-traffic-demo-none")), false);
        let leases = crate::telemetry::leases(&sys, &cfg, true);
        let state = Mutex::new(State::default());
        demo_tick(&state, &cfg, &leases);
        let s = state.lock().unwrap();
        let time = now();
        let week = s.ask(&Query { from: time as u32 - 8 * 86_400, ..Default::default() }, time);
        assert!(week.connections > 3000 && week.countries.len() >= 8 && week.sites.len() >= 8 && week.devices.len() >= 3, "{} connections", week.connections);
        assert!(week.devices.iter().all(|d| leases.iter().any(|l| l.mac == d.key)));
        assert!(week.owners.iter().any(|o| o.label.as_deref() == Some("Shenzhen Cloud Co., Ltd.")));
        assert!(s.status(&cfg)["geo"]["loaded"].as_bool().unwrap());
    }
}
