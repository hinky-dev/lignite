//! Machines on the local networks: which ones the router can see, which it
//! has seen before, and waking the ones that are asleep.
//!
//! Three sources are merged by hardware (MAC) address: hosts in the
//! configuration that reserve an address, DHCP leases, and the kernel's
//! neighbour table, which holds every machine that has exchanged traffic with
//! the router whether or not it took its address from DHCP. What the neighbour
//! table shows is remembered in `devices.json`, because the machine one wants
//! to wake is by definition not answering right now.
//!
//! Nothing here ever sends on an upstream (WAN) network: every socket is tied
//! to the interface of a local network.

use crate::identify::{self, Clues, Kind};
use crate::sys::{now, Sys};
use crate::telemetry::Lease;
use anyhow::{anyhow, bail, Result};
use lignite_core::config::{Config, Zone, ZoneKind};
use lignite_core::net::{parse_ipv4, valid_mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

const STORE: &str = "/var/lib/lignite/devices.json";
/// A machine counts as online while the router heard from it this recently.
/// An active neighbour is re-confirmed about once a minute at the slowest.
const ONLINE_SECS: u64 = 90;
/// Remembered machines are dropped after this long without a sign of life.
const FORGET_SECS: u64 = 90 * 86400;
const MAX_REMEMBERED: usize = 2000;
/// What was heard from an address is kept this long, and for this many
/// addresses, while the machine behind it is not known yet.
const UNPLACED_SECS: u64 = 120;
const MAX_UNPLACED: usize = 256;
/// The store is rewritten at most this often for a new machine, and at most
/// every `SAVE_SECS` for a changed last-seen time.
const SAVE_NEW_SECS: u64 = 60;
const SAVE_SECS: u64 = 600;
/// How long after the list was last asked for the router keeps checking on
/// quiet machines, and how long a first check takes to settle.
const WATCH_SECS: u64 = 60;
const SETTLE_SECS: u64 = 8;
/// Quiet machines older than this are not checked on; neither are more than
/// `MAX_NUDGES` at a time.
const NUDGE_AGE_SECS: u64 = 7 * 86400;
const MAX_NUDGES: usize = 48;
/// Where the empty datagram that prompts an ARP exchange is addressed. The
/// first traceroute port: universally understood as a probe, never a service.
const NUDGE_PORT: u16 = 33434;
const WOL_PORT: u16 = 9;
const SCAN_MIN_PREFIX: u8 = 24;
const SCAN_BATCH: usize = 48;
/// How often the background job looks at the neighbour table.
pub const TICK_SECS: u64 = 10;
/// The shortest pause between two scans.
pub const SCAN_GAP_SECS: u64 = 10;

// ---- the neighbour table ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Nud {
    /// Confirmed moments ago.
    Reachable,
    /// The kernel is asking right now (DELAY, PROBE).
    Checking,
    /// Known, not confirmed lately.
    Stale,
    /// Asked and got no answer (FAILED, INCOMPLETE).
    Failed,
    /// PERMANENT, NOARP: says nothing about presence.
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    pub address: Ipv4Addr,
    pub dev: String,
    pub mac: Option<String>,
    pub state: Nud,
    /// Seconds since the kernel last had proof the machine is there.
    pub confirmed: Option<u64>,
}

/// Parses `ip -json -statistics neigh show`. IPv6 entries are skipped.
pub fn parse_neighbours(json: &str) -> Vec<Neighbour> {
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(json) else { return vec![] };
    entries
        .iter()
        .filter_map(|e| {
            let address = parse_ipv4(e.get("dst")?.as_str()?)?;
            let dev = e.get("dev")?.as_str()?.to_string();
            let states: Vec<&str> = e.get("state").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let state = if states.iter().any(|s| matches!(*s, "FAILED" | "INCOMPLETE")) {
                Nud::Failed
            } else if states.contains(&"REACHABLE") {
                Nud::Reachable
            } else if states.iter().any(|s| matches!(*s, "DELAY" | "PROBE")) {
                Nud::Checking
            } else if states.contains(&"STALE") {
                Nud::Stale
            } else {
                Nud::Other
            };
            let mac = e.get("lladdr").and_then(Value::as_str).and_then(normalise_mac);
            Some(Neighbour { address, dev, mac, state, confirmed: e.get("confirmed").and_then(Value::as_u64) })
        })
        .collect()
}

pub fn neighbours(sys: &Sys) -> Vec<Neighbour> {
    parse_neighbours(&sys.run("ip", &["-json", "-statistics", "neigh", "show"]).stdout)
}

/// A hardware address as Lignite writes it: `aa:bb:cc:dd:ee:ff`. Accepts
/// dashes or no separators. Refuses group and all-zero addresses, which no
/// single machine has.
pub fn normalise_mac(input: &str) -> Option<String> {
    let mut s = input.trim().to_ascii_lowercase().replace('-', ":");
    if s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        s = s.as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap_or("")).collect::<Vec<_>>().join(":");
    }
    let first = u8::from_str_radix(s.get(0..2)?, 16).ok()?;
    (valid_mac(&s) && first & 1 == 0 && s != "00:00:00:00:00:00").then_some(s)
}

/// The networks machines live on: local ones, not upstream and not tunnels.
pub fn local_zones(cfg: &Config) -> Vec<Zone> {
    cfg.zones().into_iter().filter(|z| z.kind == ZoneKind::Lan).collect()
}

// ---- what the router remembers -----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    address: String,
    zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hostname: Option<String>,
    /// Its address last came from DHCP rather than its own settings.
    #[serde(default)]
    leased: bool,
    first_seen: u64,
    /// 0 when the machine is only known from a DHCP lease.
    last_seen: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    devices: BTreeMap<String, Seen>,
    /// What each machine has said about itself.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    clues: BTreeMap<String, Clues>,
    /// What the administrator said each machine is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    labels: BTreeMap<String, Kind>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub mac: String,
    pub name: Option<String>,
    pub address: Option<String>,
    /// The network it is on.
    pub zone: Option<String>,
    pub online: bool,
    /// When the router last heard from it. `None`: never.
    pub last_seen: Option<u64>,
    /// How it gets its address: `reserved` (a host in the configuration),
    /// `dhcp` or `static` (it set the address itself).
    pub addressing: &'static str,
    /// When its DHCP lease runs out. `None` with `dhcp`: the lease has ended.
    pub lease_expires: Option<u64>,
    /// The router remembers it by itself, so it can be forgotten.
    pub remembered: bool,
    /// The vendor of its network card, when the address says. Filled in by the
    /// caller, which holds the list.
    pub vendor: Option<String>,
    /// Common web ports found open on it. `None`: not looked at yet.
    pub ports: Option<Vec<u16>>,
    /// When it was last looked at for open ports.
    pub ports_checked: Option<u64>,
    /// What kind of thing it is (`phone`, `printer`, …), as far as can be told.
    pub kind: Option<&'static str>,
    /// What that rests on: `label` (the administrator said so), `announcement`,
    /// `request` (how it asked for its address), `name` or `vendor`.
    pub kind_from: Option<&'static str>,
    /// Its model or operating system, when it has said.
    pub detail: Option<String>,
    /// What the administrator said it is.
    pub label: Option<&'static str>,
    /// What it has said about itself, in words.
    pub clues: Vec<String>,
    /// The same, as it was heard. Used to work out the fields above.
    #[serde(skip)]
    pub heard: Option<Clues>,
}

impl Device {
    /// Works out what the machine is, once its name and vendor are filled in.
    pub fn identify(&mut self) {
        let heard = self.heard.take().unwrap_or_default();
        let label = self.label.and_then(Kind::parse);
        let id = identify::classify(&heard, label, self.name.as_deref(), self.vendor.as_deref());
        self.kind = id.kind.map(Kind::as_str);
        self.kind_from = id.from;
        self.detail = id.detail;
        self.clues = heard.in_words();
    }
}

#[derive(Default)]
pub struct Tracker {
    seen: BTreeMap<String, Seen>,
    /// From the newest look at the neighbour table.
    live: HashMap<String, Nud>,
    unanswered: HashSet<Ipv4Addr>,
    /// Open web ports by machine, and when they were looked for. Not kept
    /// across restarts: it is a picture of a moment.
    ports: HashMap<String, (Vec<u16>, u64)>,
    clues: BTreeMap<String, Clues>,
    labels: BTreeMap<String, Kind>,
    /// Heard from an address no machine is known at yet. Kept briefly, for
    /// when the machine shows up in the neighbour table.
    unplaced: HashMap<Ipv4Addr, (Clues, u64)>,
    dirty: bool,
    new_device: bool,
    saved_at: u64,
    watch_since: u64,
    watch_until: u64,
}

impl Tracker {
    pub fn load(sys: &Sys) -> Self {
        let store: Store = sys.read(STORE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let seen = store.devices.into_iter().filter_map(|(mac, s)| Some((normalise_mac(&mac)?, s))).collect();
        let clues = store.clues.into_iter().filter_map(|(mac, c)| Some((normalise_mac(&mac)?, c))).collect();
        let labels = store.labels.into_iter().filter_map(|(mac, k)| Some((normalise_mac(&mac)?, k))).collect();
        // `saved_at` stays 0: the first new machine is written down at once.
        Self { seen, clues, labels, ..Self::default() }
    }

    /// Takes in a look at the neighbour table and the current leases.
    pub fn observe(&mut self, time: u64, zones: &[Zone], neighbours: &[Neighbour], leases: &[Lease]) {
        self.live.clear();
        self.unanswered.clear();
        // One machine may answer for several addresses; keep the freshest.
        let mut best: HashMap<&str, (&Neighbour, &Zone)> = HashMap::new();
        for n in neighbours {
            let Some(zone) = zones.iter().find(|z| z.ifname == n.dev) else { continue };
            match (&n.mac, n.state) {
                (Some(mac), state) if state != Nud::Failed => {
                    let rank = |n: &Neighbour| (n.confirmed.unwrap_or(u64::MAX), u32::from(n.address));
                    if best.get(mac.as_str()).is_none_or(|(old, _)| rank(n) < rank(old)) {
                        best.insert(mac.as_str(), (n, zone));
                    }
                }
                _ => {
                    self.unanswered.insert(n.address);
                }
            }
        }
        for (mac, (n, zone)) in best {
            self.live.insert(mac.to_string(), n.state);
            let heard = match n.state {
                Nud::Reachable => Some(time.saturating_sub(n.confirmed.unwrap_or(0))),
                Nud::Stale | Nud::Checking => n.confirmed.map(|c| time.saturating_sub(c)),
                Nud::Failed | Nud::Other => None,
            };
            let address = n.address.to_string();
            match self.seen.get_mut(mac) {
                Some(s) => {
                    if s.address != address || s.zone != zone.name {
                        s.address = address;
                        s.zone = zone.name.clone();
                        self.dirty = true;
                    }
                    if heard.is_some_and(|h| h > s.last_seen) {
                        s.last_seen = heard.unwrap_or(0);
                        self.dirty = true;
                    }
                }
                None => {
                    self.seen.insert(mac.to_string(), Seen { address, zone: zone.name.clone(), hostname: None, leased: false, first_seen: time, last_seen: heard.unwrap_or(0) });
                    self.new_device = true;
                }
            }
        }
        // A lease is worth remembering too: it runs out long before a machine
        // that sleeps for a week wakes up.
        let mut leased: HashSet<String> = HashSet::new();
        for (mac, lease) in self.leases_in_use(leases) {
            let Some(zone) = lease.zone.as_ref() else { continue };
            if !zones.iter().any(|z| &z.name == zone) {
                continue;
            }
            match self.seen.get_mut(&mac) {
                Some(s) => {
                    if lease.hostname.is_some() && s.hostname != lease.hostname {
                        s.hostname = lease.hostname.clone();
                        self.dirty = true;
                    }
                }
                None => {
                    self.seen.insert(mac.clone(), Seen { address: lease.address.clone(), zone: zone.clone(), hostname: lease.hostname.clone(), leased: true, first_seen: time, last_seen: 0 });
                    self.new_device = true;
                }
            }
            leased.insert(mac);
        }
        // Where an address came from is only known while the machine is
        // around: a lease says DHCP, presence without one says its own settings.
        for (mac, s) in &mut self.seen {
            let from_dhcp = leased.contains(mac);
            if (from_dhcp || self.live.contains_key(mac)) && s.leased != from_dhcp {
                s.leased = from_dhcp;
                self.dirty = true;
            }
        }
        // What was heard from an address before its machine was known.
        if !self.unplaced.is_empty() {
            self.unplaced.retain(|_, (_, heard)| time.saturating_sub(*heard) <= UNPLACED_SECS);
            let placed: Vec<(Ipv4Addr, String)> = self.unplaced.keys().filter_map(|a| Some((*a, self.mac_at(*a)?))).collect();
            for (address, mac) in placed {
                if let Some((clues, _)) = self.unplaced.remove(&address) {
                    self.dirty |= self.clues.entry(mac).or_default().absorb(&clues);
                }
            }
        }
        self.prune(time);
    }

    /// The lease each network card is using. A card can hold several at once:
    /// an installer and the system it installs ask under different identities
    /// and are given an address each, and the first stays on the books until
    /// it runs out. The lease in use is the one for the address the card
    /// answers at now; while it is away, the one that runs out last, which is
    /// the one given last.
    fn leases_in_use<'a>(&self, leases: &'a [Lease]) -> Vec<(String, &'a Lease)> {
        let mut chosen: BTreeMap<String, &'a Lease> = BTreeMap::new();
        for lease in leases {
            let Some(mac) = normalise_mac(&lease.mac) else { continue };
            let answers_at = self.live.contains_key(&mac).then(|| self.seen.get(&mac).map(|s| s.address.as_str())).flatten();
            let rank = |l: &Lease| (answers_at == Some(l.address.as_str()), l.expires);
            if chosen.get(&mac).is_none_or(|old| rank(lease) > rank(old)) {
                chosen.insert(mac, lease);
            }
        }
        chosen.into_iter().collect()
    }

    /// The machine last seen at an address.
    fn mac_at(&self, address: Ipv4Addr) -> Option<String> {
        let text = address.to_string();
        self.seen.iter().filter(|(_, s)| s.address == text).max_by_key(|(_, s)| s.last_seen).map(|(mac, _)| mac.clone())
    }

    /// Takes in what a machine said about itself, by hardware address.
    pub fn heard_from(&mut self, mac: &str, clues: &Clues) {
        if !clues.is_empty() {
            self.dirty |= self.clues.entry(mac.to_string()).or_default().absorb(clues);
        }
    }

    /// The same for something heard on the network, where only the sender's
    /// address is known. Returns the machine, when it is a known one.
    pub fn heard_at(&mut self, time: u64, address: Ipv4Addr, clues: &Clues) -> Option<String> {
        if clues.is_empty() {
            return self.mac_at(address);
        }
        match self.mac_at(address) {
            Some(mac) => {
                self.heard_from(&mac, clues);
                Some(mac)
            }
            None => {
                if self.unplaced.len() < MAX_UNPLACED || self.unplaced.contains_key(&address) {
                    let slot = self.unplaced.entry(address).or_insert_with(|| (Clues::default(), time));
                    slot.0.absorb(clues);
                    slot.1 = time;
                }
                None
            }
        }
    }

    /// Whether a machine's UPnP description page is due to be fetched, and
    /// notes that it is being fetched now.
    pub fn describe_due(&mut self, time: u64, mac: &str) -> bool {
        let c = self.clues.entry(mac.to_string()).or_default();
        let due = c.described == 0 || time.saturating_sub(c.described) >= identify::DESCRIBE_AGAIN_SECS;
        if due {
            c.described = time.max(1);
            self.dirty = true;
        }
        due
    }

    /// Says what a machine is, or with `None` leaves it to be worked out.
    pub fn set_label(&mut self, mac: &str, kind: Option<Kind>) {
        match kind {
            Some(k) => self.labels.insert(mac.to_string(), k),
            None => self.labels.remove(mac),
        };
        self.new_device = true;
    }

    fn prune(&mut self, time: u64) {
        let age = |s: &Seen| time.saturating_sub(s.last_seen.max(s.first_seen));
        let before = self.seen.len();
        self.seen.retain(|_, s| age(s) <= FORGET_SECS);
        if self.seen.len() > MAX_REMEMBERED {
            let mut ages: Vec<u64> = self.seen.values().map(age).collect();
            ages.sort_unstable();
            let limit = ages[MAX_REMEMBERED - 1];
            self.seen.retain(|_, s| age(s) <= limit);
        }
        // Clues go with the machine. A label is the administrator's and stays
        // while the machine is known in any way; only their number is bounded.
        if self.seen.len() != before {
            let seen = &self.seen;
            self.clues.retain(|mac, _| seen.contains_key(mac));
        }
        while self.labels.len() > MAX_REMEMBERED {
            self.labels.pop_first();
        }
        self.dirty |= self.seen.len() != before;
    }

    fn is_online(&self, time: u64, mac: &str, address: Option<Ipv4Addr>) -> bool {
        let heard_recently = self.seen.get(mac).is_some_and(|s| time.saturating_sub(s.last_seen) <= ONLINE_SECS);
        heard_recently && self.live.get(mac).is_some_and(|s| *s != Nud::Failed) && !address.is_some_and(|a| self.unanswered.contains(&a))
    }

    /// Every machine known from the configuration, DHCP or the network itself.
    pub fn list(&self, time: u64, cfg: &Config, leases: &[Lease]) -> Vec<Device> {
        let mut devices: BTreeMap<String, Device> = self
            .seen
            .iter()
            .map(|(mac, s)| {
                let device = Device {
                    mac: mac.clone(),
                    name: s.hostname.clone(),
                    address: Some(s.address.clone()),
                    zone: Some(s.zone.clone()),
                    online: false,
                    last_seen: (s.last_seen > 0).then_some(s.last_seen),
                    addressing: if s.leased { "dhcp" } else { "static" },
                    lease_expires: None,
                    remembered: true,
                    vendor: None,
                    ports: None,
                    ports_checked: None,
                    kind: None,
                    kind_from: None,
                    detail: None,
                    label: None,
                    clues: vec![],
                    heard: None,
                };
                (mac.clone(), device)
            })
            .collect();
        let blank = |mac: &str| Device { mac: mac.to_string(), name: None, address: None, zone: None, online: false, last_seen: None, addressing: "static", lease_expires: None, remembered: false, vendor: None, ports: None, ports_checked: None, kind: None, kind_from: None, detail: None, label: None, clues: vec![], heard: None };
        for (mac, lease) in self.leases_in_use(leases) {
            let d = devices.entry(mac.clone()).or_insert_with(|| blank(&mac));
            d.address = Some(lease.address.clone());
            d.zone = lease.zone.clone().or(d.zone.take());
            d.name = lease.hostname.clone().or(d.name.take());
            d.addressing = "dhcp";
            d.lease_expires = Some(lease.expires);
        }
        for host in &cfg.hosts {
            match host.mac.as_deref().and_then(normalise_mac) {
                Some(mac) => {
                    let d = devices.entry(mac.clone()).or_insert_with(|| blank(&mac));
                    d.name = Some(host.name.clone());
                    d.addressing = "reserved";
                    d.address.get_or_insert_with(|| host.address.clone());
                    d.zone.get_or_insert_with(|| host.zone.clone());
                }
                // A host known only by address lends its name to whoever holds it.
                None => {
                    if let Some(d) = devices.values_mut().find(|d| d.address.as_deref() == Some(&host.address) && d.zone.as_deref() == Some(&host.zone)) {
                        d.name = Some(host.name.clone());
                    }
                }
            }
        }
        let order: HashMap<&str, usize> = cfg.networks.iter().enumerate().map(|(i, n)| (n.name.as_str(), i)).collect();
        let mut out: Vec<Device> = devices.into_values().collect();
        for d in &mut out {
            d.online = self.is_online(time, &d.mac, d.address.as_deref().and_then(parse_ipv4));
            if d.online {
                // A machine that is there is heard from all the time. Its last sign of life is
                // given to the minute, so the list only reads differently when something changed
                // and is not sent to the console anew every few seconds.
                d.last_seen = d.last_seen.map(|t| t - t % 60);
            }
            if let Some((ports, when)) = self.ports.get(&d.mac) {
                d.ports = Some(ports.clone());
                d.ports_checked = Some(*when);
            }
            d.heard = self.clues.get(&d.mac).cloned();
            d.label = self.labels.get(&d.mac).map(|k| k.as_str());
        }
        out.sort_by_key(|d| {
            let zone = d.zone.as_deref().and_then(|z| order.get(z).copied()).unwrap_or(usize::MAX);
            (zone, !d.online, d.address.as_deref().and_then(parse_ipv4).map(u32::from).unwrap_or(u32::MAX), d.mac.clone())
        });
        out
    }

    /// Quiet machines worth checking on: an empty datagram makes the kernel
    /// ask (by ARP) whether they are still there.
    fn nudge_targets(&self, time: u64, cfg: &Config, leases: &[Lease]) -> Vec<(String, Ipv4Addr)> {
        let zones = local_zones(cfg);
        self.list(time, cfg, leases)
            .iter()
            .filter(|d| !matches!(self.live.get(&d.mac), Some(Nud::Reachable | Nud::Checking)))
            .filter(|d| d.addressing == "reserved" || d.lease_expires.is_some() || d.last_seen.is_some_and(|t| time.saturating_sub(t) <= NUDGE_AGE_SECS))
            .filter_map(|d| {
                let address = parse_ipv4(d.address.as_deref()?)?;
                let zone = zones.iter().find(|z| Some(&z.name) == d.zone.as_ref() && z.cidr.is_some_and(|c| c.contains(address) && c.addr != address))?;
                Some((zone.ifname.clone(), address))
            })
            .take(MAX_NUDGES)
            .collect()
    }

    /// Notes that someone is looking at the list. True when nobody was.
    pub fn watch(&mut self, time: u64) -> bool {
        let fresh = time > self.watch_until;
        if fresh {
            self.watch_since = time;
        }
        self.watch_until = time + WATCH_SECS;
        fresh
    }

    /// False for the first seconds of a watch, while quiet machines are still
    /// being asked whether they are there.
    pub fn settled(&self, time: u64) -> bool {
        time.saturating_sub(self.watch_since) >= SETTLE_SECS
    }

    pub fn forget(&mut self, mac: &str) -> bool {
        let known = self.seen.remove(mac).is_some();
        self.live.remove(mac);
        self.ports.remove(mac);
        self.dirty |= self.clues.remove(mac).is_some() | self.labels.remove(mac).is_some();
        self.dirty |= known;
        known
    }

    /// The network a machine was last seen on.
    pub fn zone_of(&self, mac: &str) -> Option<&str> {
        self.seen.get(mac).map(|s| s.zone.as_str())
    }

    pub fn save(&mut self, sys: &Sys, time: u64) -> Result<()> {
        let store = Store { devices: self.seen.clone(), clues: self.clues.iter().filter(|(_, c)| !c.is_empty()).map(|(m, c)| (m.clone(), c.clone())).collect(), labels: self.labels.clone() };
        sys.write(STORE, &serde_json::to_string_pretty(&store)?, 0o600)?;
        self.dirty = false;
        self.new_device = false;
        self.saved_at = time;
        Ok(())
    }

    fn save_if_due(&mut self, sys: &Sys, time: u64) {
        let since = time.saturating_sub(self.saved_at);
        if (self.new_device && since >= SAVE_NEW_SECS) || (self.dirty && since >= SAVE_SECS) {
            if let Err(e) = self.save(sys, time) {
                err!("lignite: could not save the device list: {e:#}");
            }
        }
    }

    /// Invented machines for demo mode: the leases, one with a fixed address,
    /// and one that is asleep.
    fn demo(&mut self, time: u64, cfg: &Config, leases: &[Lease]) {
        // A machine that is off was last seen at one moment, not a little later every time anyone looks.
        let quiet = |t: u64| t - t % 3600;
        self.seen.clear();
        self.live.clear();
        for (i, lease) in leases.iter().enumerate() {
            let (Some(mac), Some(zone)) = (normalise_mac(&lease.mac), lease.zone.clone()) else { continue };
            let asleep = i == 1;
            self.seen.insert(mac.clone(), Seen { address: lease.address.clone(), zone, hostname: lease.hostname.clone(), leased: true, first_seen: time - 86400, last_seen: if asleep { quiet(time - 5400) } else { time } });
            if !asleep {
                self.live.insert(mac, Nud::Reachable);
            }
        }
        if let Some((zone, c)) = local_zones(cfg).into_iter().find_map(|z| z.cidr.map(|c| (z, c))) {
            let at = |n: u32| Ipv4Addr::from(u32::from(c.network()) + n).to_string();
            self.seen.insert("02:00:5e:aa:00:10".into(), Seen { address: at(10), zone: zone.name.clone(), hostname: Some("nas".into()), leased: false, first_seen: time - 40 * 86400, last_seen: time });
            self.live.insert("02:00:5e:aa:00:10".into(), Nud::Reachable);
            self.seen.insert("02:00:5e:aa:00:20".into(), Seen { address: at(20), zone: zone.name, hostname: Some("buildbox".into()), leased: false, first_seen: time - 40 * 86400, last_seen: quiet(time - 3 * 86400) });
        }
        // What such machines would say about themselves, by the names the demo gives them.
        self.clues.clear();
        if cfg.devices.identify {
            let set = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
            for (mac, s) in &self.seen {
                let clues = match s.hostname.as_deref() {
                    Some("laptop") => Clues { dhcp_options: Some("1,121,3,6,15,108,114,119,162,252,95,44,46".into()), ..Clues::default() },
                    Some("phone") => Clues { dhcp_vendor: Some("android-dhcp-14".into()), dhcp_options: Some("1,3,6,15,26,28,51,58,59,43,114,108".into()), ..Clues::default() },
                    Some("tv") => Clues { services: set(&["_googlecast._tcp"]), model: Some("Chromecast Ultra".into()), upnp_types: set(&["dial"]), ..Clues::default() },
                    Some("printer") => Clues { services: set(&["_ipp._tcp", "_scanner._tcp"]), model: Some("HP OfficeJet Pro 9010".into()), ..Clues::default() },
                    Some("thermostat") => Clues { services: set(&["_hap._tcp"]), ..Clues::default() },
                    Some("tablet") => Clues { services: set(&["_companion-link._tcp"]), model: Some("iPad13,4".into()), ..Clues::default() },
                    Some("nas") => Clues { services: set(&["_smb._tcp", "_adisk._tcp"]), upnp_types: set(&["MediaServer"]), upnp_name: Some("DiskStation".into()), upnp_vendor: Some("Synology".into()), upnp_model: Some("DS220+".into()), ..Clues::default() },
                    _ => continue,
                };
                self.clues.insert(mac.clone(), clues);
            }
        }
    }
}

/// One round of the background job: look, remember, and — while someone is
/// watching the list — check on the quiet machines.
pub fn tick(sys: &Sys, cfg: &Config, leases: &[Lease], demo: bool, tracker: &std::sync::Mutex<Tracker>) {
    let time = now();
    if demo {
        tracker.lock().unwrap().demo(time, cfg, leases);
        return;
    }
    let seen = neighbours(sys);
    let targets = {
        let mut t = tracker.lock().unwrap();
        if cfg.devices.identify {
            // What the DHCP server passed on since the last look.
            for note in identify::take_notes(sys) {
                t.heard_from(&note.mac, &note.clues());
            }
        }
        t.observe(time, &local_zones(cfg), &seen, leases);
        t.save_if_due(sys, time);
        if time <= t.watch_until { t.nudge_targets(time, cfg, leases) } else { vec![] }
    };
    nudge(sys, &targets);
}

// ---- sending ---------------------------------------------------------------------

// ---- open web ports -----------------------------------------------------------------

/// The ports a device's own web page usually lives on: access points,
/// switches, printers, cameras, storage boxes.
pub const WEB_PORTS: &[u16] = &[80, 443, 8080, 8443, 8081, 8000, 8888, 5000, 5001, 9090];
/// How long one connection attempt may take. A machine on the same network
/// answers in a millisecond or two, or not at all.
const PORT_TIMEOUT: Duration = Duration::from_millis(400);
/// The most machines looked at in one request.
const MAX_PORT_CHECKS: usize = 64;

/// Whether a port accepts a connection. The socket is tied to the device's
/// own network, so the attempt can never leave on another one.
fn port_open(ifname: &str, address: Ipv4Addr, port: u16) -> bool {
    let attempt = || -> std::io::Result<()> {
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
        socket.bind_device(Some(ifname.as_bytes()))?;
        socket.connect_timeout(&SocketAddrV4::new(address, port).into(), PORT_TIMEOUT)
    };
    attempt().is_ok()
}

/// Which of `WEB_PORTS` answer on one machine, asked all at once.
pub fn open_ports(ifname: &str, address: Ipv4Addr) -> Vec<u16> {
    std::thread::scope(|scope| {
        let attempts: Vec<_> = WEB_PORTS.iter().map(|&port| (port, scope.spawn(move || port_open(ifname, address, port)))).collect();
        attempts.into_iter().filter_map(|(port, handle)| handle.join().unwrap_or(false).then_some(port)).collect()
    })
}

/// Looks for open web ports on one machine (`mac`), or on every machine that
/// is online, and remembers what was found. Returns how many were looked at.
pub fn check_ports(sys: &Sys, cfg: &Config, leases: &[Lease], demo: bool, tracker: &std::sync::Mutex<Tracker>, mac: Option<&str>) -> usize {
    let time = now();
    let zones = local_zones(cfg);
    let targets: Vec<(String, String, Ipv4Addr, Option<String>)> = tracker
        .lock()
        .unwrap()
        .list(time, cfg, leases)
        .into_iter()
        .filter(|d| mac.map_or(d.online, |m| d.mac == m))
        .filter_map(|d| {
            let address = parse_ipv4(d.address.as_deref()?)?;
            let zone = zones.iter().find(|z| Some(&z.name) == d.zone.as_ref() && z.cidr.is_some_and(|c| c.contains(address) && c.addr != address))?;
            Some((d.mac, zone.ifname.clone(), address, d.name))
        })
        .take(MAX_PORT_CHECKS)
        .collect();
    let found: Vec<(String, Vec<u16>)> = if demo {
        // Invented, by the kind of thing the demo's names suggest.
        targets.iter().map(|(mac, _, _, name)| (mac.clone(), match name.as_deref() { Some("Application server") => vec![80, 443, 8080], Some("printer") => vec![80, 443], Some("camera") => vec![80, 8443], Some("tv") => vec![8080], _ => vec![] })).collect()
    } else if !sys.exec {
        vec![]
    } else {
        // A handful of machines at a time: each asks ten ports at once.
        targets.chunks(8).flat_map(|group| std::thread::scope(|scope| {
            let jobs: Vec<_> = group.iter().map(|(mac, ifname, address, _)| (mac.clone(), scope.spawn(move || open_ports(ifname, *address)))).collect();
            jobs.into_iter().map(|(mac, job)| (mac, job.join().unwrap_or_default())).collect::<Vec<_>>()
        })).collect()
    };
    let looked_at = found.len();
    let mut t = tracker.lock().unwrap();
    for (mac, ports) in found {
        t.ports.insert(mac, (ports, time));
    }
    looked_at
}

/// A UDP socket that can only ever send out of one interface.
fn socket_on(ifname: &str) -> std::io::Result<UdpSocket> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    socket.bind_device(Some(ifname.as_bytes()))?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

fn nudge(sys: &Sys, targets: &[(String, Ipv4Addr)]) {
    if !sys.exec {
        return;
    }
    let mut sockets: HashMap<&str, Option<UdpSocket>> = HashMap::new();
    for (ifname, address) in targets {
        if let Some(socket) = sockets.entry(ifname).or_insert_with(|| socket_on(ifname).ok()) {
            let _ = socket.send_to(&[], SocketAddrV4::new(*address, NUDGE_PORT));
        }
    }
}

/// Which networks a scan covers.
#[derive(Debug)]
pub struct ScanPlan {
    pub zones: Vec<Zone>,
    /// Local networks left out because they are too large to scan.
    pub skipped: Vec<String>,
}

fn scannable(zone: &Zone) -> bool {
    zone.kind == ZoneKind::Lan && zone.cidr.is_some_and(|c| c.prefix >= SCAN_MIN_PREFIX)
}

/// The network asked for, or every local network small enough to scan.
pub fn scan_plan(cfg: &Config, network: Option<&str>) -> Result<ScanPlan> {
    let too_large = |name: &str| anyhow!("{name} has more than 254 addresses; scanning is limited to networks of /{SCAN_MIN_PREFIX} or smaller");
    let local = local_zones(cfg);
    match network {
        Some(name) => {
            let zone = local.into_iter().find(|z| z.name == name).ok_or_else(|| anyhow!("{name} is not a local network"))?;
            if !scannable(&zone) {
                return Err(too_large(name));
            }
            Ok(ScanPlan { zones: vec![zone], skipped: vec![] })
        }
        None => {
            let (zones, rest): (Vec<Zone>, Vec<Zone>) = local.into_iter().partition(scannable);
            let skipped: Vec<String> = rest.into_iter().map(|z| z.name).collect();
            match (zones.is_empty(), skipped.first()) {
                (false, _) => Ok(ScanPlan { zones, skipped }),
                (true, Some(name)) => Err(too_large(name)),
                (true, None) => Err(anyhow!("there is no local network to scan")),
            }
        }
    }
}

/// Asks every address of a small network whether a machine is there. The
/// answers arrive in the neighbour table over the next second or two.
pub fn scan(sys: &Sys, zone: &Zone) -> Result<u32> {
    let cidr = zone.cidr.ok_or_else(|| anyhow!("{} has no address range to scan", zone.name))?;
    if !scannable(zone) {
        bail!("{} cannot be scanned: it is not a local network of 254 addresses or fewer", zone.name);
    }
    let (first, last) = (u32::from(cidr.network()) + 1, u32::from(cidr.broadcast()));
    if !sys.exec {
        return Ok(0);
    }
    let open = || socket_on(&zone.ifname).map_err(|e| anyhow!("could not send on {}: {e}", zone.ifname));
    let mut socket = open()?;
    let mut asked = 0;
    for (i, address) in (first..last).map(Ipv4Addr::from).filter(|a| *a != cidr.addr).enumerate() {
        // Each datagram waits in the kernel, counted against its socket's
        // send buffer, until its address answers or is given up on. One
        // socket for a whole network fills that buffer and the last
        // addresses are silently never asked; a fresh socket per batch
        // keeps every batch well inside it.
        if i > 0 && i % SCAN_BATCH == 0 {
            socket = open()?;
        }
        if socket.send_to(&[], SocketAddrV4::new(address, NUDGE_PORT)).is_ok() {
            asked += 1;
        }
        // Spread the ARP requests over half a second.
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(asked)
}

/// The Wake-on-LAN "magic packet": six 0xff bytes, then the machine's
/// hardware address sixteen times.
pub fn magic_packet(mac: &str) -> Option<[u8; 102]> {
    let mac = normalise_mac(mac)?;
    let mut bytes = [0u8; 6];
    for (i, part) in mac.split(':').enumerate() {
        bytes[i] = u8::from_str_radix(part, 16).ok()?;
    }
    let mut packet = [0xffu8; 102];
    for chunk in packet[6..].chunks_mut(6) {
        chunk.copy_from_slice(&bytes);
    }
    Some(packet)
}

#[derive(Debug, Serialize)]
pub struct Woken {
    pub mac: String,
    /// The networks the signal went out on.
    pub networks: Vec<String>,
    /// False when commands are off (demo mode, `--dry-run`).
    pub sent: bool,
}

/// Broadcasts a wake signal for `mac` on the given local networks.
pub fn wake(sys: &Sys, mac: &str, zones: &[Zone]) -> Result<Woken> {
    let mac = normalise_mac(mac).ok_or_else(|| anyhow!("not a hardware (MAC) address of a single machine: {mac}"))?;
    let packet = magic_packet(&mac).ok_or_else(|| anyhow!("not a hardware (MAC) address: {mac}"))?;
    if zones.is_empty() {
        bail!("there is no local network to send the wake signal on");
    }
    if !sys.exec {
        return Ok(Woken { mac, networks: zones.iter().map(|z| z.name.clone()).collect(), sent: false });
    }
    let mut networks = vec![];
    let mut failures = vec![];
    for zone in zones {
        let sent = socket_on(&zone.ifname).and_then(|socket| {
            // Three copies: the signal is a single unacknowledged broadcast.
            for i in 0..3 {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(50));
                }
                socket.send_to(&packet, SocketAddrV4::new(Ipv4Addr::BROADCAST, WOL_PORT))?;
            }
            Ok(())
        });
        match sent {
            Ok(()) => networks.push(zone.name.clone()),
            Err(e) => failures.push(format!("{} ({}): {e}", zone.name, zone.ifname)),
        }
    }
    if networks.is_empty() {
        bail!("the wake signal could not be sent: {}", failures.join("; "));
    }
    Ok(Woken { mac, networks, sent: true })
}

/// The networks to wake a machine on: the one asked for, else the one it was
/// last seen on or is configured for, else every local network.
pub fn wake_zones(cfg: &Config, tracker: &Tracker, mac: &str, network: Option<&str>) -> Result<Vec<Zone>> {
    let zones = local_zones(cfg);
    let wanted = network.map(str::to_string).or_else(|| tracker.zone_of(mac).map(str::to_string)).or_else(|| {
        cfg.hosts.iter().find(|h| h.mac.as_deref().and_then(normalise_mac).as_deref() == Some(mac)).map(|h| h.zone.clone())
    });
    match wanted {
        Some(name) => match zones.into_iter().find(|z| z.name == name) {
            Some(zone) => Ok(vec![zone]),
            None if network.is_some() => Err(anyhow!("{name} is not a local network")),
            // It was last seen on a network that no longer exists.
            None => Ok(local_zones(cfg)),
        },
        None => Ok(zones),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tells_an_open_port_from_a_closed_one() {
        // On the loopback interface, where a listener can be had without privileges.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(port_open("lo", Ipv4Addr::LOCALHOST, port), "a listening port");
        drop(listener);
        assert!(!port_open("lo", Ipv4Addr::LOCALHOST, port), "nothing listening any more");
        assert!(!port_open("no-such-port0", Ipv4Addr::LOCALHOST, port), "an interface that does not exist");
        // Only ports a web page lives on are ever tried, and each once.
        let mut unique = WEB_PORTS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), WEB_PORTS.len());
        assert!(WEB_PORTS.contains(&80) && WEB_PORTS.contains(&443) && WEB_PORTS.contains(&8080) && WEB_PORTS.contains(&8081) && WEB_PORTS.contains(&8443));
    }

    use super::*;

    const TABLE: &str = r#"[
      {"dst":"192.168.11.20","dev":"lan0","lladdr":"AA:BB:CC:00:00:20","refcnt":1,"used":3,"confirmed":2,"updated":3,"probes":1,"state":["REACHABLE"]},
      {"dst":"192.168.11.21","dev":"lan0","lladdr":"aa:bb:cc:00:00:21","used":700,"confirmed":650,"updated":640,"probes":1,"state":["STALE"]},
      {"dst":"192.168.11.22","dev":"lan0","used":4,"confirmed":900,"updated":1,"probes":6,"state":["FAILED"]},
      {"dst":"203.0.113.1","dev":"wan0","lladdr":"aa:bb:cc:00:00:01","used":1,"confirmed":0,"updated":1,"state":["REACHABLE"]},
      {"dst":"fe80::1","dev":"lan0","lladdr":"aa:bb:cc:00:00:20","state":["STALE"]},
      {"dst":"192.168.11.30","dev":"lan0","lladdr":"aa:bb:cc:00:00:20","used":90,"confirmed":80,"updated":90,"state":["STALE"]}
    ]"#;

    fn cfg() -> Config {
        Config::starter("wan0", "lan0", "192.168.11.1/24")
    }

    fn lease(mac: &str, address: &str, name: &str) -> Lease {
        Lease { mac: mac.into(), address: address.into(), hostname: Some(name.into()), expires: 5000, zone: Some("LAN".into()) }
    }

    #[test]
    fn reads_the_neighbour_table() {
        let n = parse_neighbours(TABLE);
        assert_eq!(n.len(), 5, "the IPv6 entry is skipped");
        assert_eq!(n[0], Neighbour { address: Ipv4Addr::new(192, 168, 11, 20), dev: "lan0".into(), mac: Some("aa:bb:cc:00:00:20".into()), state: Nud::Reachable, confirmed: Some(2) });
        assert_eq!((n[2].state, n[2].mac.clone()), (Nud::Failed, None));
        assert!(parse_neighbours("").is_empty());
        assert!(parse_neighbours("{}").is_empty());
    }

    #[test]
    fn hardware_addresses() {
        assert_eq!(normalise_mac(" AA-BB-CC-DD-EE-0F ").as_deref(), Some("aa:bb:cc:dd:ee:0f"));
        assert_eq!(normalise_mac("aabbccddee0f").as_deref(), Some("aa:bb:cc:dd:ee:0f"));
        assert_eq!(normalise_mac("ff:ff:ff:ff:ff:ff"), None);
        assert_eq!(normalise_mac("01:00:5e:00:00:01"), None, "a group address is not a machine");
        assert_eq!(normalise_mac("00:00:00:00:00:00"), None);
        assert_eq!(normalise_mac("aa:bb:cc:dd:ee"), None);
        assert_eq!(normalise_mac("aa:bb:cc:dd:ee:0g"), None);
        assert_eq!(normalise_mac("é0:bb:cc:dd:ee:ff"), None);
    }

    #[test]
    fn the_magic_packet() {
        let p = magic_packet("AA:BB:CC:DD:EE:0F").unwrap();
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xff; 6]);
        for copy in p[6..].chunks(6) {
            assert_eq!(copy, &[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x0f]);
        }
        assert!(magic_packet("nonsense").is_none());
    }

    #[test]
    fn merges_what_it_knows() {
        let mut cfg = cfg();
        cfg.hosts.push(lignite_core::config::Host { id: "h1".into(), name: "build-1".into(), address: "192.168.11.21".into(), zone: "LAN".into(), mac: None, position: [0.0; 3] });
        cfg.hosts.push(lignite_core::config::Host { id: "h2".into(), name: "printer".into(), address: "192.168.11.40".into(), zone: "LAN".into(), mac: Some("AA:BB:CC:00:00:40".into()), position: [0.0; 3] });
        let leases = [lease("aa:bb:cc:00:00:50", "192.168.11.150", "phone")];
        let mut t = Tracker::default();
        t.observe(10_000, &local_zones(&cfg), &parse_neighbours(TABLE), &leases);
        let list = t.list(10_000, &cfg, &leases);
        let by = |mac: &str| list.iter().find(|d| d.mac == mac).unwrap_or_else(|| panic!("{mac} missing"));

        assert_eq!(list.len(), 4, "nothing from the WAN side, nothing without a hardware address");
        // Seen on the network with an address of its own choosing; the freshest of its two addresses wins.
        let d = by("aa:bb:cc:00:00:20");
        assert_eq!((d.address.as_deref(), d.addressing, d.online, d.last_seen), (Some("192.168.11.20"), "static", true, Some(9_960)), "an online machine's last sign of life is given to the minute");
        // Not confirmed for a while: known, not online; named after the host with that address.
        let d = by("aa:bb:cc:00:00:21");
        assert_eq!((d.name.as_deref(), d.online, d.last_seen), (Some("build-1"), false, Some(9_350)));
        // Reserved in the configuration, never seen.
        let d = by("aa:bb:cc:00:00:40");
        assert_eq!((d.name.as_deref(), d.addressing, d.online, d.last_seen, d.remembered), (Some("printer"), "reserved", false, None, false));
        // A lease, never in the neighbour table: remembered for later.
        let d = by("aa:bb:cc:00:00:50");
        assert_eq!((d.name.as_deref(), d.addressing, d.lease_expires, d.remembered), (Some("phone"), "dhcp", Some(5000), true));
        // Online machines first, then by address.
        assert_eq!(list.iter().map(|d| &d.mac[15..]).collect::<Vec<_>>(), ["20", "21", "40", "50"]);

        // The lease is gone and so is the neighbour entry: the machine is still listed, with its name.
        t.observe(20_000, &local_zones(&cfg), &[], &[]);
        let later = t.list(20_000, &cfg, &[]);
        let d = later.iter().find(|d| d.mac == "aa:bb:cc:00:00:50").unwrap();
        assert_eq!((d.name.as_deref(), d.address.as_deref(), d.addressing, d.lease_expires, d.online), (Some("phone"), Some("192.168.11.150"), "dhcp", None, false));
        assert!(!later.iter().any(|d| d.online));
    }

    #[test]
    fn a_card_with_two_leases_is_listed_with_the_one_it_uses() {
        // An installer and the system it installed were each given an address. The
        // installer's lease is still on the books, and comes last in the file.
        let cfg = cfg();
        let zones = local_zones(&cfg);
        let mac = "0c:7a:15:00:00:e0";
        let installed = Lease { expires: 9_000, ..lease(mac, "192.168.11.198", "optiplex") };
        let installer = Lease { expires: 7_000, ..lease(mac, "192.168.11.197", "archiso") };
        let answers_at = |address: &str, other: &str| {
            parse_neighbours(&format!(
                r#"[{{"dst":"{address}","dev":"lan0","lladdr":"{mac}","used":2,"confirmed":1,"updated":2,"state":["REACHABLE"]}},
                    {{"dst":"{other}","dev":"lan0","used":4,"confirmed":900,"updated":1,"probes":6,"state":["FAILED"]}}]"#
            ))
        };
        let row = |t: &Tracker, leases: &[Lease]| {
            let list = t.list(10_000, &cfg, leases);
            assert_eq!(list.len(), 1, "one card, one row");
            (list[0].name.clone().unwrap(), list[0].address.clone().unwrap(), list[0].online, list[0].lease_expires)
        };
        let now = ("optiplex".to_string(), "192.168.11.198".to_string(), true, Some(9_000));

        // Whichever way round the file has them, and however often it is looked at.
        for leases in [[installed.clone(), installer.clone()], [installer.clone(), installed.clone()]] {
            let mut t = Tracker::default();
            for _ in 0..2 {
                t.observe(10_000, &zones, &answers_at("192.168.11.198", "192.168.11.197"), &leases);
                assert_eq!(row(&t, &leases), now);
                assert_eq!(t.seen[mac].hostname.as_deref(), Some("optiplex"), "the name kept is the one in use, not each in turn");
            }
            // Away: no address to go by, so the lease given last, with its name.
            let mut away = Tracker::default();
            away.observe(10_000, &zones, &[], &leases);
            assert_eq!(row(&away, &leases), ("optiplex".to_string(), "192.168.11.198".to_string(), false, Some(9_000)));
            // Back in the installer: the address it answers at decides, not the later date.
            let mut t = Tracker::default();
            t.observe(10_000, &zones, &answers_at("192.168.11.197", "192.168.11.198"), &leases);
            assert_eq!(row(&t, &leases), ("archiso".to_string(), "192.168.11.197".to_string(), true, Some(7_000)));
        }
    }

    #[test]
    fn a_machine_that_stops_answering_is_offline_at_once() {
        let cfg = cfg();
        let zones = local_zones(&cfg);
        let mut t = Tracker::default();
        t.observe(1000, &zones, &parse_neighbours(TABLE), &[]);
        assert!(t.list(1000, &cfg, &[]).iter().any(|d| d.mac == "aa:bb:cc:00:00:20" && d.online));
        let gone = r#"[{"dst":"192.168.11.20","dev":"lan0","used":1,"confirmed":5,"updated":1,"state":["FAILED"]}]"#;
        t.observe(1005, &zones, &parse_neighbours(gone), &[]);
        let d = t.list(1005, &cfg, &[]).into_iter().find(|d| d.mac == "aa:bb:cc:00:00:20").unwrap();
        assert_eq!((d.online, d.last_seen), (false, Some(998)));
    }

    #[test]
    fn checks_on_quiet_machines_only_inside_local_networks() {
        let mut cfg = cfg();
        cfg.hosts.push(lignite_core::config::Host { id: "h".into(), name: "elsewhere".into(), address: "10.9.9.9".into(), zone: "LAN".into(), mac: Some("aa:bb:cc:00:00:99".into()), position: [0.0; 3] });
        let leases = [lease("aa:bb:cc:00:00:50", "192.168.11.150", "phone")];
        let mut t = Tracker::default();
        t.observe(10_000, &local_zones(&cfg), &parse_neighbours(TABLE), &leases);
        let targets = t.nudge_targets(10_000, &cfg, &leases);
        // Not the one just confirmed, not the address outside the network; yes the stale one and the lease.
        assert_eq!(targets, [("lan0".to_string(), Ipv4Addr::new(192, 168, 11, 21)), ("lan0".to_string(), Ipv4Addr::new(192, 168, 11, 150))]);
        // A machine with its own address that has been silent for weeks is left alone.
        assert_eq!(t.nudge_targets(10_000 + 30 * 86400, &cfg, &[]).len(), 0);
    }

    #[test]
    fn forgets_what_it_is_told_to_and_what_is_old() {
        let cfg = cfg();
        let zones = local_zones(&cfg);
        let mut t = Tracker::default();
        t.observe(10_000, &zones, &parse_neighbours(TABLE), &[]);
        assert!(t.forget("aa:bb:cc:00:00:21"));
        assert!(!t.forget("aa:bb:cc:00:00:21"));
        assert_eq!(t.list(10_000, &cfg, &[]).len(), 1);
        t.observe(10_000 + FORGET_SECS + 1, &zones, &[], &[]);
        assert!(t.list(10_000 + FORGET_SECS + 1, &cfg, &[]).is_empty());
    }

    #[test]
    fn a_list_in_which_nothing_happened_reads_the_same() {
        // The console is only sent the list when it changes, so a machine that is simply
        // still there must not make it read differently every few seconds.
        let cfg = cfg();
        let table = |confirmed: u64| format!(r#"[{{"dst":"192.168.11.20","dev":"lan0","lladdr":"aa:bb:cc:00:00:20","confirmed":{confirmed},"state":["REACHABLE"]}}]"#);
        let at = |time: u64, confirmed: u64| {
            let mut t = Tracker::default();
            t.observe(time, &local_zones(&cfg), &parse_neighbours(&table(confirmed)), &[]);
            serde_json::to_string(&t.list(time, &cfg, &[])).unwrap()
        };
        assert_eq!(at(12_010, 2), at(12_040, 1));
        assert!(at(12_010, 2).contains(r#""online":true"#) && at(12_010, 2).contains(r#""lastSeen":12000"#));
        // A minute on, or once it has gone, the list does say something new.
        assert_ne!(at(12_010, 2), at(12_100, 2));
        assert_ne!(at(12_010, 2), at(12_010, 400));
    }

    #[test]
    fn keeps_what_each_machine_says_about_itself() {
        let dir = std::env::temp_dir().join(format!("lignite-clues-{}", std::process::id()));
        let sys = Sys::new(Some(dir.clone()), false);
        let cfg = cfg();
        let zones = local_zones(&cfg);
        let leases = [lease("aa:bb:cc:00:00:50", "192.168.11.150", "kitchen")];
        let said = |services: &[&str]| Clues { services: services.iter().map(|s| s.to_string()).collect(), ..Clues::default() };
        let mut t = Tracker::default();
        // Heard before the machine is known: kept by address, and placed once it shows up.
        assert_eq!(t.heard_at(10_000, "192.168.11.20".parse().unwrap(), &said(&["_ipp._tcp"])), None);
        t.observe(10_000, &zones, &parse_neighbours(TABLE), &leases);
        assert_eq!(t.heard_at(10_001, "192.168.11.20".parse().unwrap(), &said(&["_scanner._tcp"])).as_deref(), Some("aa:bb:cc:00:00:20"));
        // The DHCP server's note comes by hardware address.
        t.heard_from("aa:bb:cc:00:00:50", &Clues { dhcp_vendor: Some("android-dhcp-14".into()), ..Clues::default() });
        let identified = |t: &Tracker| {
            let mut list = t.list(10_002, &cfg, &leases);
            list.iter_mut().for_each(Device::identify);
            list
        };
        let list = identified(&t);
        let by = |list: &[Device], mac: &str| list.iter().position(|d| d.mac == mac).unwrap();
        let printer = &list[by(&list, "aa:bb:cc:00:00:20")];
        assert_eq!((printer.kind, printer.kind_from, printer.clues.as_slice()), (Some("printer"), Some("announcement"), ["Bonjour: _ipp._tcp, _scanner._tcp".to_string()].as_slice()));
        let phone = &list[by(&list, "aa:bb:cc:00:00:50")];
        assert_eq!((phone.kind, phone.kind_from, phone.detail.as_deref(), phone.label), (Some("phone"), Some("request"), Some("Android"), None));
        // What the administrator says wins, survives a restart, and can be taken back.
        t.set_label("aa:bb:cc:00:00:50", Some(Kind::Tablet));
        t.save(&sys, 10_003).unwrap();
        let mut again = Tracker::load(&sys);
        let list = identified(&again);
        let tablet = &list[by(&list, "aa:bb:cc:00:00:50")];
        assert_eq!((tablet.kind, tablet.kind_from, tablet.label, tablet.detail.as_deref()), (Some("tablet"), Some("label"), Some("tablet"), Some("Android")));
        assert_eq!(list[by(&list, "aa:bb:cc:00:00:20")].kind, Some("printer"), "clues are remembered too");
        again.set_label("aa:bb:cc:00:00:50", None);
        assert_eq!(identified(&again)[by(&list, "aa:bb:cc:00:00:50")].kind_from, Some("request"));
        // A description page is fetched once a day at most.
        assert!(again.describe_due(20_000, "aa:bb:cc:00:00:20"));
        assert!(!again.describe_due(20_500, "aa:bb:cc:00:00:20"));
        assert!(again.describe_due(20_000 + 86_400, "aa:bb:cc:00:00:20"));
        // Forgetting a machine forgets what it said; a stranger's words are not kept for long.
        assert!(again.forget("aa:bb:cc:00:00:20"));
        again.observe(10_004, &zones, &[], &leases);
        assert!(identified(&again).iter().all(|d| d.mac != "aa:bb:cc:00:00:20"));
        again.heard_at(30_000, "192.168.11.99".parse().unwrap(), &said(&["_hap._tcp"]));
        again.observe(30_500, &zones, &[], &leases);
        assert!(again.unplaced.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn remembers_across_restarts() {
        let dir = std::env::temp_dir().join(format!("lignite-devices-{}", std::process::id()));
        let sys = Sys::new(Some(dir.clone()), false);
        let cfg = cfg();
        let mut t = Tracker::default();
        t.observe(now(), &local_zones(&cfg), &parse_neighbours(TABLE), &[lease("aa:bb:cc:00:00:20", "192.168.11.20", "desk")]);
        t.save(&sys, now()).unwrap();
        let again = Tracker::load(&sys);
        let list = again.list(now(), &cfg, &[]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name.as_deref(), Some("desk"));
        assert!(!list[0].online, "a restart knows who exists, not who is there now");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn picks_the_network_to_wake_on() {
        let mut cfg = cfg();
        let mut second = cfg.networks[1].clone();
        second.name = "Lab".into();
        second.interface = "lab0".into();
        second.address = Some("192.168.12.1/24".into());
        cfg.networks.push(second);
        let mut t = Tracker::default();
        t.observe(100, &local_zones(&cfg), &parse_neighbours(TABLE), &[]);
        let names = |r: Result<Vec<Zone>>| r.map(|z| z.into_iter().map(|z| z.name).collect::<Vec<_>>()).map_err(|e| e.to_string());
        assert_eq!(names(wake_zones(&cfg, &t, "aa:bb:cc:00:00:20", None)), Ok(vec!["LAN".to_string()]));
        assert_eq!(names(wake_zones(&cfg, &t, "aa:bb:cc:00:00:20", Some("Lab"))), Ok(vec!["Lab".to_string()]));
        assert_eq!(names(wake_zones(&cfg, &t, "aa:bb:cc:00:00:77", None)), Ok(vec!["LAN".to_string(), "Lab".to_string()]), "unknown machine: every local network");
        assert!(names(wake_zones(&cfg, &t, "aa:bb:cc:00:00:20", Some("WAN"))).is_err(), "never on the upstream side");
        // A scan covers the network asked for, or every local network small enough.
        cfg.networks[2].address = Some("10.20.0.1/16".into());
        let plan = scan_plan(&cfg, None).unwrap();
        assert_eq!((plan.zones.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), plan.skipped), (vec!["LAN"], vec!["Lab".to_string()]));
        assert_eq!(scan_plan(&cfg, Some("LAN")).unwrap().zones.len(), 1);
        assert!(scan_plan(&cfg, Some("Lab")).unwrap_err().to_string().contains("more than 254"));
        assert!(scan_plan(&cfg, Some("WAN")).unwrap_err().to_string().contains("not a local network"));
        cfg.networks[1].address = Some("10.30.0.1/16".into());
        assert!(scan_plan(&cfg, None).is_err(), "nothing small enough to scan");
        // Dry runs send nothing and say so.
        let dry = wake(&Sys::new(None, false), "AA-BB-CC-00-00-20", &local_zones(&cfg)).unwrap();
        assert_eq!((dry.mac.as_str(), dry.sent, dry.networks.len()), ("aa:bb:cc:00:00:20", false, 2));
    }
}
