//! Telling machines apart: what kind of thing each one is.
//!
//! Nothing here probes a machine. The clues are things machines say about
//! themselves: the details of their request for an address (which the DHCP
//! server passes on), and what they announce on the network, by Bonjour
//! (mDNS) and by UPnP (SSDP). The one connection the router ever opens is to
//! fetch the description page a UPnP device advertised, from that device.
//!
//! The clues are turned into a kind (`Kind`) by fixed rules, strongest first:
//! what the administrator said, what the machine announced, how it asked for
//! its address, its name, and last the vendor of its network card. The answer
//! always says which of those it rests on, because the weaker ones are guesses.

use crate::sys::Sys;
use lignite_core::render::DHCP_NOTES_DIR;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;
pub const SSDP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
pub const SSDP_PORT: u16 = 1900;
/// A description page is fetched again after this long.
pub const DESCRIBE_AGAIN_SECS: u64 = 86400;
/// The most of a description page that is read.
pub const DESCRIPTION_LIMIT: usize = 256 * 1024;
const MAX_TEXT: usize = 96;
const MAX_SET: usize = 48;

// ---- kinds ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Phone,
    Tablet,
    Computer,
    /// Televisions and the boxes plugged into them.
    Tv,
    Speaker,
    Printer,
    Console,
    /// Network storage.
    Storage,
    Camera,
    /// Routers, switches, access points.
    Network,
    /// Smart-home things: plugs, bulbs, thermostats, sensors.
    Iot,
    Other,
}

pub const KINDS: &[Kind] = &[Kind::Phone, Kind::Tablet, Kind::Computer, Kind::Tv, Kind::Speaker, Kind::Printer, Kind::Console, Kind::Storage, Kind::Camera, Kind::Network, Kind::Iot, Kind::Other];

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Phone => "phone",
            Kind::Tablet => "tablet",
            Kind::Computer => "computer",
            Kind::Tv => "tv",
            Kind::Speaker => "speaker",
            Kind::Printer => "printer",
            Kind::Console => "console",
            Kind::Storage => "storage",
            Kind::Camera => "camera",
            Kind::Network => "network",
            Kind::Iot => "iot",
            Kind::Other => "other",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        KINDS.iter().copied().find(|k| k.as_str() == text)
    }
}

// ---- clues ---------------------------------------------------------------------------

/// Everything a machine has said about itself, as far as the router heard.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Clues {
    /// The vendor class in its request for an address (DHCP option 60).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dhcp_vendor: Option<String>,
    /// The options it asks the DHCP server for, in its order (option 55).
    /// Each operating system has its own list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dhcp_options: Option<String>,
    /// Bonjour service types it announces, such as `_ipp._tcp`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub services: BTreeSet<String>,
    /// The model it gives in a Bonjour announcement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// UPnP device types it announces, such as `MediaRenderer`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub upnp_types: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_server: Option<String>,
    /// From the description page it advertises.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_vendor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_model: Option<String>,
    /// When its description page was last fetched. 0: never.
    #[serde(skip_serializing_if = "is_zero")]
    pub described: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Text from the network, cut down to something safe to keep and show.
pub fn tidy(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

impl Clues {
    pub fn is_empty(&self) -> bool {
        *self == Clues::default()
    }

    /// Adds what was just heard. True when that changed anything.
    pub fn absorb(&mut self, new: &Clues) -> bool {
        let before = self.clone();
        let take = |mine: &mut Option<String>, theirs: &Option<String>| {
            if theirs.is_some() {
                *mine = theirs.clone();
            }
        };
        take(&mut self.dhcp_vendor, &new.dhcp_vendor);
        take(&mut self.dhcp_options, &new.dhcp_options);
        take(&mut self.model, &new.model);
        take(&mut self.upnp_server, &new.upnp_server);
        take(&mut self.upnp_name, &new.upnp_name);
        take(&mut self.upnp_vendor, &new.upnp_vendor);
        take(&mut self.upnp_model, &new.upnp_model);
        for s in &new.services {
            if self.services.len() < MAX_SET {
                self.services.insert(s.clone());
            }
        }
        for t in &new.upnp_types {
            if self.upnp_types.len() < MAX_SET {
                self.upnp_types.insert(t.clone());
            }
        }
        self.described = self.described.max(new.described);
        *self != before
    }

    /// The clues in words, for showing why a machine was taken for what it is.
    pub fn in_words(&self) -> Vec<String> {
        let mut out = vec![];
        if !self.services.is_empty() || self.model.is_some() {
            let services = self.services.iter().cloned().collect::<Vec<_>>().join(", ");
            out.push(match (&self.model, services.is_empty()) {
                (Some(m), false) => format!("Bonjour: {m} ({services})"),
                (Some(m), true) => format!("Bonjour: {m}"),
                (None, _) => format!("Bonjour: {services}"),
            });
        }
        if !self.upnp_types.is_empty() || self.upnp_name.is_some() || self.upnp_server.is_some() {
            let what: Vec<String> = [self.upnp_name.clone(), upnp_product(self), (!self.upnp_types.is_empty()).then(|| self.upnp_types.iter().cloned().collect::<Vec<_>>().join(", ")), self.upnp_server.clone()].into_iter().flatten().collect();
            out.push(format!("UPnP: {}", what.join(" · ")));
        }
        if self.dhcp_vendor.is_some() || self.dhcp_options.is_some() {
            let what: Vec<String> = [self.dhcp_vendor.as_ref().map(|v| format!("vendor class {v}")), self.dhcp_options.as_ref().map(|o| format!("asks for options {o}"))].into_iter().flatten().collect();
            out.push(format!("Address request: {}", what.join(", ")));
        }
        out
    }
}

fn upnp_product(c: &Clues) -> Option<String> {
    match (&c.upnp_vendor, &c.upnp_model) {
        (Some(v), Some(m)) if !m.to_ascii_lowercase().contains(&v.to_ascii_lowercase()) => Some(format!("{v} {m}")),
        (_, Some(m)) => Some(m.clone()),
        (Some(v), None) => Some(v.clone()),
        (None, None) => None,
    }
}

// ---- from clues to a kind ---------------------------------------------------------------

/// What a machine was taken for, and on what grounds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Identity {
    pub kind: Option<Kind>,
    /// `label` (the administrator said so), `announcement`, `request` (how
    /// it asked for its address), `name` or `vendor`.
    pub from: Option<&'static str>,
    /// A model or operating system, when one is known.
    pub detail: Option<String>,
}

/// Works out what a machine is. `label` is what the administrator said.
pub fn classify(clues: &Clues, label: Option<Kind>, name: Option<&str>, vendor: Option<&str>) -> Identity {
    let announced = from_announcements(clues);
    let requested = from_request(clues);
    let detail = announced.as_ref().and_then(|(_, d)| d.clone()).or_else(|| announced_product(clues)).or_else(|| requested.1.clone());
    let (kind, from) = if let Some(k) = label {
        (Some(k), Some("label"))
    } else if let Some((Some(k), _)) = announced {
        (Some(k), Some("announcement"))
    } else if let Some(k) = requested.0 {
        (Some(k), Some("request"))
    } else if let Some(k) = name.and_then(from_name) {
        (Some(k), Some("name"))
    } else if let Some(k) = vendor.and_then(from_vendor) {
        (Some(k), Some("vendor"))
    } else {
        (None, None)
    };
    Identity { kind, from, detail }
}

fn announced_product(c: &Clues) -> Option<String> {
    c.model.clone().or_else(|| upnp_product(c)).or_else(|| c.upnp_name.clone())
}

const PRINTING: &[&str] = &["_ipp._tcp", "_ipps._tcp", "_printer._tcp", "_pdl-datastream._tcp", "_scanner._tcp", "_uscan._tcp", "_uscans._tcp"];
const SMART_HOME: &[&str] = &["_hap._tcp", "_hap._udp", "_homekit._tcp", "_matter._tcp", "_matterc._udp", "_esphomelib._tcp", "_shelly._tcp", "_hue._tcp", "_miio._udp", "_ewelink._tcp"];
const CAMERAS: &[&str] = &["_axis-video._tcp", "_rtsp._tcp", "_dahua._tcp"];
const TELEVISION: &[&str] = &["_androidtvremote2._tcp", "_androidtvremote._tcp", "_amzn-wplay._tcp", "_roku-rcp._tcp", "_viziocast._tcp", "_webos-second-screen._tcp", "_samsungmsf._tcp"];
const AUDIO: &[&str] = &["_sonos._tcp", "_spotify-connect._tcp", "_soundtouch._tcp", "_heos-audio._tcp"];
const STORAGE: &[&str] = &["_adisk._tcp", "_nfs._tcp"];
const COMPUTING: &[&str] = &["_workstation._tcp", "_ssh._tcp", "_sftp-ssh._tcp", "_rfb._tcp", "_smb._tcp", "_afpovertcp._tcp", "_nvstream._tcp", "_rdp._tcp"];

/// What a model name says. Apple's identifiers (`iPhone14,2`, `MacBookPro18,3`,
/// `AppleTV11,1`, `AudioAccessory5,1`) say it outright.
fn kind_of_model(model: &str) -> Option<Kind> {
    let m = model.to_ascii_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| m.starts_with(p));
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if starts(&["iphone", "ipod"]) {
        Some(Kind::Phone)
    } else if starts(&["ipad"]) {
        Some(Kind::Tablet)
    } else if starts(&["appletv"]) || has(&["chromecast", "fire tv", "firetv", "roku", "shield", "bravia", "smart tv", " tv"]) {
        Some(Kind::Tv)
    } else if starts(&["audioaccessory"]) || has(&["homepod", "google home", "nest mini", "nest audio", "nest hub", "speaker", "sonos", "soundbar", "echo"]) {
        Some(Kind::Speaker)
    } else if starts(&["mac", "imac"]) {
        Some(Kind::Computer)
    } else if starts(&["watch"]) {
        Some(Kind::Other)
    } else if has(&["xbox", "playstation", "nintendo"]) {
        Some(Kind::Console)
    } else if has(&["timecapsule", "time capsule", "diskstation", "readynas"]) {
        Some(Kind::Storage)
    } else if has(&["airport"]) {
        Some(Kind::Network)
    } else {
        None
    }
}

/// What its Bonjour and UPnP announcements say. `None` when it announced
/// nothing; a kind of `None` when what it announced does not settle it.
fn from_announcements(c: &Clues) -> Option<(Option<Kind>, Option<String>)> {
    if c.services.is_empty() && c.model.is_none() && c.upnp_types.is_empty() && c.upnp_server.is_none() && c.upnp_name.is_none() && c.upnp_model.is_none() {
        return None;
    }
    let has = |list: &[&str]| list.iter().any(|s| c.services.contains(*s));
    let upnp = |name: &str| c.upnp_types.iter().any(|t| t.eq_ignore_ascii_case(name));
    let upnp_text = [c.upnp_name.as_deref(), c.upnp_model.as_deref(), c.upnp_vendor.as_deref(), c.upnp_server.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| upnp_text.contains(w));

    let kind = if has(PRINTING) || upnp("Printer") {
        Some(Kind::Printer)
    } else if let Some(k) = c.model.as_deref().and_then(kind_of_model) {
        Some(k)
    } else if says(&["xbox", "playstation", "nintendo"]) {
        Some(Kind::Console)
    } else if has(CAMERAS) || upnp("DigitalSecurityCamera") {
        Some(Kind::Camera)
    } else if upnp("ZonePlayer") || has(AUDIO) || (upnp("MediaRenderer") && says(&["speaker", "sonos", "soundbar", "audio", "receiver", "heos"])) {
        Some(Kind::Speaker)
    } else if has(TELEVISION) || has(&["_googlecast._tcp", "_airplay._tcp"]) || upnp("MediaRenderer") || upnp("dial") || upnp("roku") || says(&[" tv", "television", "bravia", "roku"]) {
        Some(Kind::Tv)
    } else if has(&["_raop._tcp"]) {
        Some(Kind::Speaker)
    } else if has(SMART_HOME) || says(&["philips hue", "hue bridge"]) {
        Some(Kind::Iot)
    } else if upnp("InternetGatewayDevice") || upnp("WANDevice") || upnp("WANConnectionDevice") || upnp("WFADevice") || upnp("WLANAccessPointDevice") {
        Some(Kind::Network)
    } else if has(STORAGE) || upnp("MediaServer") {
        Some(Kind::Storage)
    } else if has(COMPUTING) || says(&["windows"]) {
        Some(Kind::Computer)
    } else {
        None
    };
    let detail = c.model.clone().or_else(|| upnp_product(c)).or_else(|| c.upnp_name.clone());
    Some((kind, detail))
}

/// What the way it asked for an address says: a kind when that is telling,
/// and the operating system when it shows.
fn from_request(c: &Clues) -> (Option<Kind>, Option<String>) {
    let vendor = c.dhcp_vendor.as_deref().unwrap_or("").to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| vendor.contains(w));
    if vendor.starts_with("android-dhcp") {
        return (Some(Kind::Phone), Some("Android".into()));
    }
    if vendor.starts_with("msft") {
        return (Some(Kind::Computer), Some("Windows".into()));
    }
    if has(&["xbox", "playstation", "nintendo"]) || vendor.starts_with("ps4") || vendor.starts_with("ps5") {
        return (Some(Kind::Console), None);
    }
    if has(&["laserjet", "jetdirect", "printer", "epson", "brother", "lexmark", "xerox", "kyocera"]) {
        return (Some(Kind::Printer), None);
    }
    if has(&["ubnt", "unifi", "cisco", "aruba", "mikrotik", "ruckus", "meraki"]) {
        return (Some(Kind::Network), None);
    }
    if has(&["roku"]) {
        return (Some(Kind::Tv), None);
    }
    // Apple's systems send no vendor class, but ask for a list of options
    // nothing else asks for; a Mac adds three to what a phone or tablet asks.
    if let Some(options) = c.dhcp_options.as_deref() {
        if options.starts_with("1,121,3,6,15") && options.contains(",252") {
            return if options.ends_with(",95,44,46") { (Some(Kind::Computer), Some("macOS".into())) } else { (Some(Kind::Phone), Some("iPhone or iPad".into())) };
        }
        if options.starts_with("1,3,6,15,31,33,43,44,46,47") {
            return (Some(Kind::Computer), Some("Windows".into()));
        }
    }
    if vendor.starts_with("dhcpcd") || vendor.starts_with("udhcp") || vendor.starts_with("systemd") {
        return (None, Some("Linux".into()));
    }
    (None, None)
}

/// What its name says. Names are whatever someone typed, so only words that
/// are hard to mistake count.
pub fn from_name(name: &str) -> Option<Kind> {
    let n = name.to_ascii_lowercase();
    let words: Vec<&str> = n.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |parts: &[&str]| parts.iter().any(|p| n.contains(p));
    let word = |list: &[&str]| words.iter().any(|w| list.contains(w));
    // Printers name themselves by vendor prefix and serial: BRN001122AABB, NPI1A2B3C, HP1A2B3C.
    let serial = |prefix: &str| words.iter().any(|w| w.len() >= prefix.len() + 6 && w.starts_with(prefix) && w[prefix.len()..].bytes().all(|b| b.is_ascii_hexdigit()));
    if has(&["iphone"]) {
        Some(Kind::Phone)
    } else if has(&["ipad"]) || word(&["tablet", "tab"]) {
        Some(Kind::Tablet)
    } else if has(&["appletv", "apple-tv", "chromecast", "firetv", "fire-tv", "roku", "bravia", "webos"]) || word(&["tv", "shield"]) || words.iter().any(|w| w.len() > 2 && w.ends_with("tv")) {
        Some(Kind::Tv)
    } else if has(&["homepod", "sonos", "soundbar", "speaker", "google-home", "nest-mini", "nest-audio"]) || word(&["echo", "alexa"]) {
        Some(Kind::Speaker)
    } else if has(&["printer", "laserjet", "officejet", "deskjet", "epson", "brother"]) || serial("brn") || serial("npi") || serial("hp") {
        Some(Kind::Printer)
    } else if has(&["playstation", "xbox", "nintendo", "steamdeck"]) || word(&["ps4", "ps5"]) {
        Some(Kind::Console)
    } else if has(&["synology", "diskstation", "qnap", "truenas", "unraid", "readynas", "mycloud"]) || word(&["nas"]) {
        Some(Kind::Storage)
    } else if has(&["camera", "doorbell", "ipcam", "reolink", "wyze"]) || word(&["cam"]) {
        Some(Kind::Camera)
    } else if has(&["router", "gateway", "unifi", "openwrt", "mikrotik", "accesspoint", "extender", "repeater"]) || word(&["ap", "switch", "eero", "orbi", "ubnt"]) {
        Some(Kind::Network)
    } else if has(&["shelly", "tasmota", "sonoff", "tuya", "thermostat", "esp32", "esp8266", "wemo", "roomba"]) || word(&["esp", "hue", "plug", "bulb", "lamp", "sensor", "nest", "kasa"]) {
        Some(Kind::Iot)
    } else if has(&["android", "galaxy", "pixel", "oneplus", "phone"]) {
        Some(Kind::Phone)
    } else if has(&["macbook", "imac", "macmini", "mac-mini", "laptop", "desktop", "thinkpad", "workstation", "surface"]) || word(&["pc", "mac"]) {
        Some(Kind::Computer)
    } else if has(&["watch"]) {
        Some(Kind::Other)
    } else {
        None
    }
}

/// What the vendor of its network card says, for the vendors that make
/// mostly one kind of thing. The weakest clue there is.
pub fn from_vendor(vendor: &str) -> Option<Kind> {
    let v = vendor.to_ascii_lowercase();
    let has = |names: &[&str]| names.iter().any(|n| v.contains(n));
    if has(&["synology", "qnap"]) {
        Some(Kind::Storage)
    } else if has(&["sonos"]) {
        Some(Kind::Speaker)
    } else if has(&["roku"]) {
        Some(Kind::Tv)
    } else if has(&["nintendo", "sony interactive"]) {
        Some(Kind::Console)
    } else if has(&["hikvision", "dahua", "axis communications", "reolink", "amcrest", "wyze"]) {
        Some(Kind::Camera)
    } else if has(&["espressif", "tuya", "allterco", "shelly", "nest labs", "signify", "philips lighting", "itead"]) {
        Some(Kind::Iot)
    } else if has(&["brother industries", "seiko epson", "lexmark", "xerox", "kyocera"]) {
        Some(Kind::Printer)
    } else if has(&["ubiquiti", "mikrotik", "aruba", "cisco", "ruckus", "juniper", "zyxel", "eero", "arris", "netgear"]) {
        Some(Kind::Network)
    } else if has(&["raspberry pi", "dell", "lenovo", "micro-star", "giga-byte", "asrock", "framework", "intel corporate"]) {
        Some(Kind::Computer)
    } else {
        None
    }
}

// ---- Bonjour (mDNS) ----------------------------------------------------------------------

/// Reads a (possibly compressed) name at `at`. Returns it lower-cased with
/// dots, and where the record goes on.
fn dns_name(packet: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut next = None;
    let mut jumps = 0;
    loop {
        let len = *packet.get(at)? as usize;
        if len == 0 {
            return Some((name, next.unwrap_or(at + 1)));
        }
        if len & 0xc0 == 0xc0 {
            let to = ((len & 0x3f) << 8) | *packet.get(at + 1)? as usize;
            next.get_or_insert(at + 2);
            jumps += 1;
            if jumps > 16 || to >= packet.len() {
                return None;
            }
            at = to;
            continue;
        }
        if len > 63 || name.len() > 255 {
            return None;
        }
        let label = packet.get(at + 1..at + 1 + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(label).to_lowercase());
        at += 1 + len;
    }
}

/// The service type in a name such as `Kitchen._ipp._tcp.local` or
/// `_universal._sub._ipp._tcp.local`: `_ipp._tcp`.
fn service_in(name: &str) -> Option<String> {
    let labels: Vec<&str> = name.split('.').collect();
    let i = labels.iter().position(|l| *l == "_tcp" || *l == "_udp")?;
    let service = labels.get(i.checked_sub(1)?)?;
    (service.starts_with('_') && service.len() > 1 && *service != "_services" && *service != "_sub").then(|| format!("{service}.{}", labels[i]))
}

/// What one Bonjour message says about its sender. Questions say what a
/// machine is looking for, not what it is, so only answers count.
pub fn parse_mdns(packet: &[u8]) -> Clues {
    let mut clues = Clues::default();
    if packet.len() < 12 || packet[2] & 0x80 == 0 {
        return clues;
    }
    let count = |i: usize| u16::from_be_bytes([packet[i], packet[i + 1]]) as usize;
    let (questions, records) = (count(4), count(6) + count(8) + count(10));
    let mut at = 12;
    for _ in 0..questions {
        let Some((_, next)) = dns_name(packet, at) else { return clues };
        at = next + 4;
    }
    let mut model: Option<(u8, String)> = None;
    for _ in 0..records.min(256) {
        let Some((name, next)) = dns_name(packet, at) else { break };
        let Some(head) = packet.get(next..next + 10) else { break };
        let kind = u16::from_be_bytes([head[0], head[1]]);
        let len = u16::from_be_bytes([head[8], head[9]]) as usize;
        let data_at = next + 10;
        let Some(data) = packet.get(data_at..data_at + len) else { break };
        at = data_at + len;
        let service = match kind {
            // A pointer: from the list of all services to one type, or from a type to an instance of it.
            12 if name.starts_with("_services._dns-sd._udp") => dns_name(packet, data_at).and_then(|(target, _)| service_in(&target)),
            12 | 16 | 33 => service_in(&name),
            _ => None,
        };
        if let Some(s) = service.filter(|s| s != "_device-info._tcp") {
            if clues.services.len() < MAX_SET {
                clues.services.insert(s);
            }
        }
        if kind == 16 {
            // Text entries: a length, then `key=value`. The model is under a different key by vendor.
            let mut i = 0;
            while i < data.len() {
                let n = data[i] as usize;
                let Some(entry) = data.get(i + 1..i + 1 + n) else { break };
                i += 1 + n;
                let text = String::from_utf8_lossy(entry);
                let Some((key, value)) = text.split_once('=') else { continue };
                let rank = match (key.to_ascii_lowercase().as_str(), name.contains("_device-info._tcp")) {
                    ("model", true) => 4,
                    ("md", _) => 3,
                    ("ty", _) => 3,
                    ("model", false) => 2,
                    ("am", _) => 1,
                    _ => continue,
                };
                if let Some(value) = tidy(value) {
                    if model.as_ref().is_none_or(|(r, _)| rank > *r) {
                        model = Some((rank, value));
                    }
                }
            }
        }
    }
    clues.model = model.map(|(_, m)| m);
    clues
}

/// The question every Bonjour machine answers with the service types it has.
pub fn mdns_question() -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in ["_services", "_dns-sd", "_udp", "local"] {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 12, 0, 1]);
    q
}

// ---- UPnP (SSDP) -------------------------------------------------------------------------

/// The question UPnP devices answer with what they are.
pub const SSDP_QUESTION: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: ssdp:all\r\n\r\n";

/// What one UPnP announcement or answer says, and where its description is.
/// Searches say what a machine is looking for, so they are skipped.
pub fn parse_ssdp(text: &str) -> Option<(Clues, Option<String>)> {
    let mut lines = text.split("\r\n");
    let first = lines.next()?.to_ascii_uppercase();
    if !(first.starts_with("NOTIFY ") || first.starts_with("HTTP/1.1 200") || first.starts_with("HTTP/1.0 200")) {
        return None;
    }
    let mut clues = Clues::default();
    let mut location = None;
    for line in lines {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "nts" if value.eq_ignore_ascii_case("ssdp:byebye") => return None,
            "nt" | "st" => {
                if let Some(t) = upnp_type(value) {
                    clues.upnp_types.insert(t);
                }
            }
            "server" => clues.upnp_server = tidy(value),
            "location" => location = tidy(value),
            _ => {}
        }
    }
    Some((clues, location))
}

/// `urn:schemas-upnp-org:device:MediaRenderer:1` is a `MediaRenderer`. Of the
/// services only the two that mark a television are kept.
fn upnp_type(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("roku:ecp") {
        return Some("roku".into());
    }
    if lower.contains(":service:dial:") {
        return Some("dial".into());
    }
    let parts: Vec<&str> = value.split(':').collect();
    let i = parts.iter().position(|p| p.eq_ignore_ascii_case("device"))?;
    let name = parts.get(i + 1)?;
    (!name.is_empty() && name.len() <= 48 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| name.to_string())
}

/// A description address is only followed back to the machine that sent it:
/// plain http, at the sender's own address.
pub fn description_target(location: &str, sender: Ipv4Addr) -> Option<(u16, String)> {
    let rest = location.strip_prefix("http://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (address, port) = match host.rsplit_once(':') {
        Some((a, p)) => (a, p.parse::<u16>().ok()?),
        None => (host, 80),
    };
    let ok_path = path.len() <= 512 && path.bytes().all(|b| b.is_ascii_graphic());
    (address.parse::<Ipv4Addr>().ok()? == sender && port != 0 && ok_path).then(|| (port, path.to_string()))
}

fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    let raw = xml[start..end].replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'");
    tidy(&raw)
}

/// What a UPnP description page says: the first device's name, vendor and
/// model, and every device type on it.
pub fn parse_description(xml: &str) -> Clues {
    let mut clues = Clues { upnp_name: xml_text(xml, "friendlyName"), upnp_vendor: xml_text(xml, "manufacturer"), upnp_model: xml_text(xml, "modelName"), ..Clues::default() };
    let mut rest = xml;
    while let Some(i) = rest.find("<deviceType>") {
        rest = &rest[i + 12..];
        let Some(end) = rest.find("</deviceType>") else { break };
        if let Some(t) = upnp_type(rest[..end].trim()) {
            if clues.upnp_types.len() < MAX_SET {
                clues.upnp_types.insert(t);
            }
        }
        rest = &rest[end..];
    }
    clues
}

/// Fetches a description page from a device on `ifname`. One plain request,
/// a short wait, and no more than `DESCRIPTION_LIMIT` read.
pub fn fetch_description(ifname: &str, address: Ipv4Addr, port: u16, path: &str) -> std::io::Result<String> {
    use std::io::{Read, Write};
    let wait = std::time::Duration::from_secs(2);
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    socket.bind_device(Some(ifname.as_bytes()))?;
    socket.connect_timeout(&std::net::SocketAddrV4::new(address, port).into(), wait)?;
    let mut stream: std::net::TcpStream = socket.into();
    stream.set_read_timeout(Some(wait))?;
    stream.set_write_timeout(Some(wait))?;
    write!(stream, "GET {path} HTTP/1.0\r\nHost: {address}:{port}\r\nUser-Agent: Lignite\r\nConnection: close\r\n\r\n")?;
    let mut body = Vec::new();
    stream.take(DESCRIPTION_LIMIT as u64).read_to_end(&mut body)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

// ---- what the DHCP server passes on -------------------------------------------------------

/// What a machine said in its request for an address.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DhcpNote {
    pub mac: String,
    pub vendor_class: Option<String>,
    pub options: Option<String>,
}

impl DhcpNote {
    pub fn clues(&self) -> Clues {
        Clues { dhcp_vendor: self.vendor_class.clone(), dhcp_options: self.options.clone(), ..Clues::default() }
    }
}

/// Builds the note for one call of the DHCP server's script: its arguments
/// (`add|old|del`, MAC, address, name) and the two things it puts in the
/// environment. `None` when there is nothing worth writing down.
pub fn dhcp_note(args: &[String], vendor_class: Option<&str>, options: Option<&str>) -> Option<DhcpNote> {
    let (action, mac) = (args.first()?, args.get(1)?);
    if action != "add" && action != "old" {
        return None;
    }
    let mac = crate::devices::normalise_mac(mac)?;
    let vendor_class = vendor_class.and_then(tidy);
    // Option numbers and commas only: nothing else is ever stored.
    let options = options.map(str::trim).filter(|o| !o.is_empty() && o.len() <= 400 && o.bytes().all(|b| b.is_ascii_digit() || b == b',')).map(str::to_string);
    (vendor_class.is_some() || options.is_some()).then_some(DhcpNote { mac, vendor_class, options })
}

/// Leaves a note where the daemon will find it. Called from the DHCP
/// server's script, so it must be quick and must never fail loudly.
pub fn leave_note(sys: &Sys, note: &DhcpNote) -> std::io::Result<()> {
    sys.mkdir(DHCP_NOTES_DIR, 0o700)?;
    let text = serde_json::to_string(note).map_err(std::io::Error::other)?;
    sys.write(&format!("{DHCP_NOTES_DIR}/{}.json", note.mac.replace(':', "-")), &text, 0o600).map(|_| ())
}

/// Takes in the notes left since the last look, and clears them away.
pub fn take_notes(sys: &Sys) -> Vec<DhcpNote> {
    let mut notes = vec![];
    for name in sys.list(DHCP_NOTES_DIR).into_iter().filter(|n| n.ends_with(".json")).take(512) {
        let path = format!("{DHCP_NOTES_DIR}/{name}");
        if let Some(mut note) = sys.read(&path).and_then(|t| serde_json::from_str::<DhcpNote>(&t).ok()) {
            if let Some(mac) = crate::devices::normalise_mac(&note.mac) {
                note.mac = mac;
                note.vendor_class = note.vendor_class.as_deref().and_then(tidy);
                notes.push(note);
            }
        }
        let _ = sys.remove(&path);
    }
    notes
}

// ---- listening ----------------------------------------------------------------------------

use crate::daemon::App;
use crate::sys::now;
use lignite_core::config::Zone;
use std::net::{SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::UdpSocket;

/// Description pages being fetched right now, and the most at once.
static FETCHING: AtomicUsize = AtomicUsize::new(0);
const MAX_FETCHES: usize = 4;

/// The router's ears on the local networks, for as long as it is kept.
pub struct Listening {
    key: String,
    /// False when a network could not be joined yet (its address is not up).
    complete: bool,
    zones: Vec<Zone>,
    bonjour: Option<Arc<UdpSocket>>,
    upnp: Option<Arc<UdpSocket>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// A socket that hears a group on the given local networks and nowhere else.
/// Other programs on the router (a media server, share discovery) may hold
/// the same port; everyone gets a copy of what is sent to the group.
fn group_socket(port: u16, group: Ipv4Addr, zones: &[Zone]) -> std::io::Result<(UdpSocket, bool)> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_multicast_all_v4(false)?;
    socket.set_multicast_loop_v4(false)?;
    socket.set_multicast_ttl_v4(1)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    let mut complete = true;
    for address in zones.iter().filter_map(|z| z.cidr.map(|c| c.addr)) {
        complete &= socket.join_multicast_v4(&group, &address).is_ok();
    }
    socket.set_nonblocking(true)?;
    Ok((UdpSocket::from_std(socket.into())?, complete))
}

impl Listening {
    fn start(app: &Arc<App>, zones: Vec<Zone>, key: String) -> Self {
        let mut l = Listening { key, complete: true, zones: zones.clone(), bonjour: None, upnp: None, tasks: vec![] };
        for (port, group, bonjour) in [(MDNS_PORT, MDNS_GROUP, true), (SSDP_PORT, SSDP_GROUP, false)] {
            match group_socket(port, group, &zones) {
                Ok((socket, complete)) => {
                    let socket = Arc::new(socket);
                    l.complete &= complete;
                    l.tasks.push(tokio::spawn(hear(app.clone(), socket.clone(), zones.clone(), bonjour)));
                    if bonjour { l.bonjour = Some(socket) } else { l.upnp = Some(socket) }
                }
                Err(e) => err!("lignite: cannot listen for device announcements on port {port}: {e}"),
            }
        }
        l
    }

    /// Asks every machine on the local networks to say what it is: one
    /// Bonjour question and one UPnP search per network. Nothing else is sent.
    pub fn ask(&self) {
        // Sent straight through the socket: one small datagram never has to wait.
        let send = |socket: &Option<Arc<UdpSocket>>, out_of: Ipv4Addr, what: &[u8], group: Ipv4Addr, port: u16| {
            let Some(socket) = socket else { return };
            let raw = socket2::SockRef::from(&**socket);
            if raw.set_multicast_if_v4(&out_of).is_ok() {
                let _ = raw.send_to(what, &SocketAddrV4::new(group, port).into());
            }
        };
        for address in self.zones.iter().filter_map(|z| z.cidr.map(|c| c.addr)) {
            send(&self.bonjour, address, &mdns_question(), MDNS_GROUP, MDNS_PORT);
            send(&self.upnp, address, SSDP_QUESTION.as_bytes(), SSDP_GROUP, SSDP_PORT);
        }
    }
}

/// Brings the listening in line with the configuration: `zones` are the
/// local networks to listen on, or `None` when devices are not to be told
/// apart. Called on every round of the device job.
pub fn sync(app: &Arc<App>, zones: Option<Vec<Zone>>) {
    let mut slot = app.listening.lock().unwrap();
    let Some(zones) = zones.filter(|z| !z.is_empty()) else {
        *slot = None;
        return;
    };
    let key = zones.iter().map(|z| format!("{}={:?}", z.ifname, z.cidr.map(|c| c.addr))).collect::<Vec<_>>().join(" ");
    match slot.as_ref() {
        Some(l) if l.key == key && l.complete => {}
        // The same networks, one of which was not up before: try again, quietly.
        Some(l) if l.key == key => {
            *slot = None;
            *slot = Some(Listening::start(app, zones, key));
        }
        _ => {
            *slot = None;
            let l = Listening::start(app, zones, key);
            l.ask();
            *slot = Some(l);
        }
    }
}

async fn hear(app: Arc<App>, socket: Arc<UdpSocket>, zones: Vec<Zone>, bonjour: bool) {
    let mut buf = vec![0u8; 9000];
    loop {
        let (n, from) = match socket.recv_from(&mut buf).await {
            Ok(got) => got,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };
        let SocketAddr::V4(from) = from else { continue };
        let sender = *from.ip();
        // Only machines on a local network, speaking from their own address.
        let Some(zone) = zones.iter().find(|z| z.cidr.is_some_and(|c| c.contains(sender) && c.addr != sender)) else { continue };
        if bonjour {
            let clues = parse_mdns(&buf[..n]);
            if !clues.is_empty() {
                app.devices.lock().unwrap().heard_at(now(), sender, &clues);
            }
            continue;
        }
        let Some((clues, location)) = parse_ssdp(&String::from_utf8_lossy(&buf[..n])) else { continue };
        let mac = app.devices.lock().unwrap().heard_at(now(), sender, &clues);
        let (Some(mac), Some((port, path))) = (mac, location.and_then(|l| description_target(&l, sender))) else { continue };
        if FETCHING.load(Ordering::Relaxed) >= MAX_FETCHES || !app.devices.lock().unwrap().describe_due(now(), &mac) {
            continue;
        }
        FETCHING.fetch_add(1, Ordering::Relaxed);
        let (app, ifname) = (app.clone(), zone.ifname.clone());
        tokio::task::spawn_blocking(move || {
            if let Ok(page) = fetch_description(&ifname, sender, port, &path) {
                let body = page.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&page);
                app.devices.lock().unwrap().heard_from(&mac, &parse_description(body));
            }
            FETCHING.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clues(services: &[&str]) -> Clues {
        Clues { services: services.iter().map(|s| s.to_string()).collect(), ..Clues::default() }
    }

    /// A Bonjour answer: pointer records, and text records with entries.
    fn mdns(response: bool, pointers: &[(&str, &str)], texts: &[(&str, &[&str])]) -> Vec<u8> {
        fn name(out: &mut Vec<u8>, n: &str) {
            for label in n.split('.') {
                out.push(label.len() as u8);
                out.extend_from_slice(label.as_bytes());
            }
            out.push(0);
        }
        let mut p = vec![0, 0, if response { 0x84 } else { 0 }, 0, 0, 0];
        p.extend_from_slice(&((pointers.len() + texts.len()) as u16).to_be_bytes());
        p.extend_from_slice(&[0, 0, 0, 0]);
        for (owner, target) in pointers {
            name(&mut p, owner);
            let mut data = vec![];
            name(&mut data, target);
            p.extend_from_slice(&[0, 12, 0, 1, 0, 0, 0, 120]);
            p.extend_from_slice(&(data.len() as u16).to_be_bytes());
            p.extend_from_slice(&data);
        }
        for (owner, entries) in texts {
            name(&mut p, owner);
            let mut data = vec![];
            for e in *entries {
                data.push(e.len() as u8);
                data.extend_from_slice(e.as_bytes());
            }
            p.extend_from_slice(&[0, 16, 0x80, 1, 0, 0, 0, 120]);
            p.extend_from_slice(&(data.len() as u16).to_be_bytes());
            p.extend_from_slice(&data);
        }
        p
    }

    #[test]
    fn reads_what_a_machine_announces_by_bonjour() {
        let printer = mdns(true, &[("_ipp._tcp.local", "Brother HL._ipp._tcp.local"), ("_services._dns-sd._udp.local", "_scanner._tcp.local")], &[("Brother HL._ipp._tcp.local", &["txtvers=1", "ty=Brother HL-L2350DW series", "note="])]);
        let c = parse_mdns(&printer);
        assert_eq!(c.services, ["_ipp._tcp", "_scanner._tcp"].iter().map(|s| s.to_string()).collect());
        assert_eq!(c.model.as_deref(), Some("Brother HL-L2350DW series"));
        // The model an Apple machine gives about itself outranks the one in a service's text.
        let mac = mdns(true, &[("_airplay._tcp.local", "Den._airplay._tcp.local")], &[("Den._airplay._tcp.local", &["model=AppleTV6,2"]), ("Den._device-info._tcp.local", &["model=MacBookPro18,3", "osxvers=23"])]);
        let c = parse_mdns(&mac);
        assert_eq!((c.model.as_deref(), c.services.len()), (Some("MacBookPro18,3"), 1), "device-info is not a service: {c:?}");
        // Subtypes name the service they belong to.
        assert_eq!(parse_mdns(&mdns(true, &[("_universal._sub._ipp._tcp.local", "X._ipp._tcp.local")], &[])).services.into_iter().collect::<Vec<_>>(), ["_ipp._tcp"]);
        // A question says what a machine is looking for, not what it is.
        assert!(parse_mdns(&mdns(false, &[("_googlecast._tcp.local", "TV._googlecast._tcp.local")], &[])).is_empty());
    }

    #[test]
    fn bonjour_from_strangers_cannot_hurt() {
        // Truncated at every length, a name that points at itself, and noise.
        let good = mdns(true, &[("_ipp._tcp.local", "P._ipp._tcp.local")], &[("P._ipp._tcp.local", &["ty=Printer"])]);
        for cut in 0..good.len() {
            let _ = parse_mdns(&good[..cut]);
        }
        let mut looped = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 1, 0, 2, 0xc0, 12];
        assert!(parse_mdns(&looped).is_empty());
        looped[12] = 0xff;
        assert!(parse_mdns(&looped).is_empty());
        assert!(parse_mdns(&[0xff; 600]).is_empty());
        // Compressed names are followed.
        let mut packet = mdns(true, &[("_hap._tcp.local", "Lamp._hap._tcp.local")], &[]);
        let at = packet.len();
        packet[7] = 2;
        packet.extend_from_slice(&[4, b'L', b'a', b'm', b'p', 0xc0, 12, 0, 16, 0, 1, 0, 0, 0, 1, 0, 6, 5, b'm', b'd', b'=', b'X', b'1']);
        let c = parse_mdns(&packet);
        assert!(at > 12 && c.services.contains("_hap._tcp") && c.model.as_deref() == Some("X1"), "{c:?}");
        // Control characters and endless text are cut down.
        assert_eq!(tidy("  Living\u{7}Room\n ").as_deref(), Some("LivingRoom"));
        assert_eq!(tidy(&"x".repeat(500)).unwrap().len(), MAX_TEXT);
        assert_eq!(tidy(" \n"), None);
    }

    #[test]
    fn reads_what_a_machine_announces_by_upnp() {
        let notify = "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: urn:schemas-upnp-org:device:MediaRenderer:1\r\nNTS: ssdp:alive\r\nSERVER: Linux/4.1 UPnP/1.0 Samsung\r\nLOCATION: http://192.168.10.50:9197/dmr\r\n\r\n";
        let (c, location) = parse_ssdp(notify).unwrap();
        assert_eq!(c.upnp_types.iter().collect::<Vec<_>>(), ["MediaRenderer"]);
        assert_eq!((c.upnp_server.as_deref(), location.as_deref()), (Some("Linux/4.1 UPnP/1.0 Samsung"), Some("http://192.168.10.50:9197/dmr")));
        let answer = "HTTP/1.1 200 OK\r\nst: urn:dial-multiscreen-org:service:dial:1\r\nlocation: http://192.168.10.51:8008/ssdp/device-desc.xml\r\n\r\n";
        assert_eq!(parse_ssdp(answer).unwrap().0.upnp_types.iter().collect::<Vec<_>>(), ["dial"]);
        assert_eq!(parse_ssdp("NOTIFY * HTTP/1.1\r\nNT: roku:ecp\r\n\r\n").unwrap().0.upnp_types.iter().collect::<Vec<_>>(), ["roku"]);
        // Root-device and uuid lines, and other services, say nothing about the kind.
        assert!(parse_ssdp("NOTIFY * HTTP/1.1\r\nNT: upnp:rootdevice\r\nNT: uuid:1234\r\nNT: urn:schemas-upnp-org:service:AVTransport:1\r\n\r\n").unwrap().0.is_empty());
        // Searching for something, or leaving, is not an announcement of what one is.
        assert!(parse_ssdp("M-SEARCH * HTTP/1.1\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n").is_none());
        assert!(parse_ssdp("NOTIFY * HTTP/1.1\r\nNT: urn:schemas-upnp-org:device:MediaRenderer:1\r\nNTS: ssdp:byebye\r\n\r\n").is_none());
        assert!(parse_ssdp("").is_none());
    }

    #[test]
    fn a_description_is_only_fetched_from_the_machine_that_advertised_it() {
        let sender = Ipv4Addr::new(192, 168, 10, 50);
        assert_eq!(description_target("http://192.168.10.50:9197/dmr", sender), Some((9197, "/dmr".into())));
        assert_eq!(description_target("http://192.168.10.50", sender), Some((80, "/".into())));
        for elsewhere in ["http://192.168.10.1:80/admin", "http://10.0.0.1/x", "http://example.com/x", "https://192.168.10.50/x", "http://192.168.10.50:0/x", "http://192.168.10.50/a b", "ftp://192.168.10.50/x", "http://192.168.10.50@10.0.0.1/x"] {
            assert_eq!(description_target(elsewhere, sender), None, "{elsewhere}");
        }
        let page = "<?xml version=\"1.0\"?><root><device><deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType><friendlyName>[TV] Living &amp; Dining</friendlyName><manufacturer>Samsung Electronics</manufacturer><modelName>UE55</modelName><deviceList><device><deviceType>urn:dial-multiscreen-org:device:dialreceiver:1</deviceType></device></deviceList></device></root>";
        let c = parse_description(page);
        assert_eq!((c.upnp_name.as_deref(), c.upnp_vendor.as_deref(), c.upnp_model.as_deref()), (Some("[TV] Living & Dining"), Some("Samsung Electronics"), Some("UE55")));
        assert_eq!(c.upnp_types.iter().collect::<Vec<_>>(), ["MediaRenderer", "dialreceiver"]);
        assert!(parse_description("not xml at all <friendlyName>").is_empty());
    }

    #[test]
    fn announcements_settle_what_a_machine_is() {
        let kind = |c: &Clues| classify(c, None, None, None);
        let with_model = |services: &[&str], model: &str| Clues { model: Some(model.into()), ..clues(services) };
        assert_eq!(kind(&clues(&["_ipp._tcp", "_http._tcp"])).kind, Some(Kind::Printer));
        assert_eq!(kind(&with_model(&["_companion-link._tcp"], "iPhone14,2")).kind, Some(Kind::Phone));
        assert_eq!(kind(&with_model(&["_companion-link._tcp"], "iPad13,4")).kind, Some(Kind::Tablet));
        assert_eq!(kind(&with_model(&["_airplay._tcp", "_raop._tcp"], "AppleTV11,1")).kind, Some(Kind::Tv));
        assert_eq!(kind(&with_model(&["_airplay._tcp", "_raop._tcp"], "AudioAccessory5,1")).kind, Some(Kind::Speaker));
        assert_eq!(kind(&with_model(&["_airplay._tcp", "_smb._tcp"], "MacBookPro18,3")).kind, Some(Kind::Computer));
        assert_eq!(kind(&with_model(&["_googlecast._tcp"], "Chromecast Ultra")).kind, Some(Kind::Tv));
        assert_eq!(kind(&with_model(&["_googlecast._tcp"], "Google Nest Mini")).kind, Some(Kind::Speaker));
        assert_eq!(kind(&clues(&["_googlecast._tcp"])).kind, Some(Kind::Tv));
        assert_eq!(kind(&clues(&["_raop._tcp"])).kind, Some(Kind::Speaker));
        assert_eq!(kind(&clues(&["_hap._tcp"])).kind, Some(Kind::Iot));
        assert_eq!(kind(&clues(&["_adisk._tcp", "_smb._tcp"])).kind, Some(Kind::Storage));
        assert_eq!(kind(&clues(&["_ssh._tcp", "_workstation._tcp"])).kind, Some(Kind::Computer));
        let id = kind(&with_model(&["_ipp._tcp"], "Brother HL-L2350DW series"));
        assert_eq!((id.from, id.detail.as_deref()), (Some("announcement"), Some("Brother HL-L2350DW series")));
        // An announcement that settles nothing leaves the weaker clues their say, and still gives the model.
        let apple = classify(&with_model(&["_companion-link._tcp"], "Unknown9,9"), None, Some("someones-ipad"), None);
        assert_eq!((apple.kind, apple.from, apple.detail.as_deref()), (Some(Kind::Tablet), Some("name"), Some("Unknown9,9")));

        let upnp = |types: &[&str], name: &str, server: &str| Clues { upnp_types: types.iter().map(|s| s.to_string()).collect(), upnp_name: tidy(name), upnp_server: tidy(server), ..Clues::default() };
        assert_eq!(kind(&upnp(&["MediaRenderer"], "[TV] Samsung", "")).kind, Some(Kind::Tv));
        assert_eq!(kind(&upnp(&["MediaRenderer", "ZonePlayer"], "Kitchen", "Linux UPnP/1.0 Sonos/70")).kind, Some(Kind::Speaker));
        assert_eq!(kind(&upnp(&["MediaRenderer"], "Xbox One", "Microsoft-Windows/10.0 UPnP/1.0")).kind, Some(Kind::Console));
        assert_eq!(kind(&upnp(&["InternetGatewayDevice"], "Access point", "")).kind, Some(Kind::Network));
        assert_eq!(kind(&upnp(&["MediaServer"], "DiskStation", "")).kind, Some(Kind::Storage));
        assert_eq!(kind(&upnp(&["dial"], "", "")).kind, Some(Kind::Tv));
        let tv = Clues { upnp_vendor: Some("Samsung Electronics".into()), upnp_model: Some("UE55".into()), ..upnp(&["MediaRenderer"], "Living room", "") };
        assert_eq!(kind(&tv).detail.as_deref(), Some("Samsung Electronics UE55"));
    }

    #[test]
    fn weaker_clues_are_used_in_order_and_say_what_they_are() {
        let request = |vendor: Option<&str>, options: Option<&str>| Clues { dhcp_vendor: vendor.map(String::from), dhcp_options: options.map(String::from), ..Clues::default() };
        let id = classify(&request(Some("android-dhcp-14"), Some("1,3,6,15,26,28,51,58,59,43,114,108")), None, None, None);
        assert_eq!((id.kind, id.from, id.detail.as_deref()), (Some(Kind::Phone), Some("request"), Some("Android")));
        let id = classify(&request(Some("MSFT 5.0"), None), None, None, None);
        assert_eq!((id.kind, id.detail.as_deref()), (Some(Kind::Computer), Some("Windows")));
        assert_eq!(classify(&request(None, Some("1,121,3,6,15,108,114,119,162,252")), None, None, None).detail.as_deref(), Some("iPhone or iPad"));
        let mac = classify(&request(None, Some("1,121,3,6,15,108,114,119,162,252,95,44,46")), None, None, None);
        assert_eq!((mac.kind, mac.detail.as_deref()), (Some(Kind::Computer), Some("macOS")));
        assert_eq!(classify(&request(Some("Hewlett-Packard JetDirect"), None), None, None, None).kind, Some(Kind::Printer));
        assert_eq!(classify(&request(Some("PS5"), None), None, None, None).kind, Some(Kind::Console));
        // An operating system alone is worth showing but settles no kind: the name decides.
        let pi = classify(&request(Some("dhcpcd-9.4.1:Linux-6.1:aarch64"), None), None, Some("nas"), Some("Raspberry Pi Trading Ltd"));
        assert_eq!((pi.kind, pi.from, pi.detail.as_deref()), (Some(Kind::Storage), Some("name"), Some("Linux")));

        for (name, kind) in [("Emmas-iPhone", Kind::Phone), ("ipad-kitchen", Kind::Tablet), ("LivingRoomTV", Kind::Tv), ("roku-ultra", Kind::Tv), ("BRN001122AABB", Kind::Printer), ("NPI1A2B3C", Kind::Printer), ("HP1A2B3C4D", Kind::Printer), ("PS5-123", Kind::Console), ("nas", Kind::Storage), ("front-door-cam", Kind::Camera), ("ESP_1A2B3C", Kind::Iot), ("shellyplug-s-1234", Kind::Iot), ("DESKTOP-4KQ2", Kind::Computer), ("macbook-pro", Kind::Computer), ("Galaxy-S23", Kind::Phone), ("unifi-ap", Kind::Network), ("echo-dot", Kind::Speaker)] {
            assert_eq!(from_name(name), Some(kind), "{name}");
        }
        // Words that only look alike prove nothing.
        for name in ["espresso", "camille", "nasturtium", "tabitha", "happy", "capital", "buildbox", "hpc-node"] {
            assert_eq!(from_name(name), None, "{name}");
        }
        assert_eq!(from_vendor("Synology Incorporated"), Some(Kind::Storage));
        assert_eq!(from_vendor("Espressif Inc."), Some(Kind::Iot));
        assert_eq!(from_vendor("Apple, Inc."), None, "Apple makes everything");
        assert_eq!(from_vendor("Private address"), None);

        // Strongest first: what was said outright, then announcements, the request, the name, the vendor.
        let everything = Clues { dhcp_vendor: Some("android-dhcp-14".into()), ..clues(&["_ipp._tcp"]) };
        assert_eq!(classify(&everything, Some(Kind::Camera), Some("nas"), Some("Sonos, Inc.")).from, Some("label"));
        assert_eq!(classify(&everything, None, Some("nas"), Some("Sonos, Inc.")).kind, Some(Kind::Printer));
        assert_eq!(classify(&request(Some("android-dhcp-14"), None), None, Some("nas"), Some("Sonos, Inc.")).from, Some("request"));
        assert_eq!(classify(&Clues::default(), None, Some("nas"), Some("Sonos, Inc.")).from, Some("name"));
        let weakest = classify(&Clues::default(), None, Some("x"), Some("Sonos, Inc."));
        assert_eq!((weakest.kind, weakest.from), (Some(Kind::Speaker), Some("vendor")));
        assert_eq!(classify(&Clues::default(), None, None, None), Identity::default());
        for k in KINDS {
            assert_eq!(Kind::parse(k.as_str()), Some(*k));
        }
        assert_eq!(Kind::parse("toaster"), None);
    }

    #[test]
    fn clues_add_up_and_can_be_put_in_words() {
        let mut c = Clues::default();
        assert!(c.absorb(&Clues { model: Some("Chromecast".into()), ..clues(&["_googlecast._tcp"]) }));
        assert!(!c.absorb(&clues(&["_googlecast._tcp"])), "hearing the same again changes nothing");
        assert!(c.absorb(&Clues { dhcp_vendor: Some("android-dhcp-12".into()), dhcp_options: Some("1,3,6".into()), upnp_types: ["dial".to_string()].into(), upnp_name: Some("Den TV".into()), described: 50, ..Clues::default() }));
        assert_eq!((c.model.as_deref(), c.described, c.services.len()), (Some("Chromecast"), 50, 1));
        assert_eq!(c.in_words(), ["Bonjour: Chromecast (_googlecast._tcp)", "UPnP: Den TV · dial", "Address request: vendor class android-dhcp-12, asks for options 1,3,6"]);
        // What is kept is bounded however much a machine sends.
        let many: Vec<String> = (0..200).map(|i| format!("_s{i}._tcp")).collect();
        c.absorb(&Clues { services: many.into_iter().collect(), ..Clues::default() });
        assert_eq!(c.services.len(), MAX_SET);
        let json = serde_json::to_string(&Clues::default()).unwrap();
        assert_eq!(json, "{}", "nothing known takes no room");
        assert_eq!(mdns_question().len(), 12 + 30 + 4);
    }

    #[test]
    fn the_dhcp_server_s_notes() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let note = dhcp_note(&args(&["add", "AA:BB:CC:00:11:22", "192.168.10.50", "phone"]), Some("android-dhcp-14"), Some("1,3,6,15")).unwrap();
        assert_eq!(note, DhcpNote { mac: "aa:bb:cc:00:11:22".into(), vendor_class: Some("android-dhcp-14".into()), options: Some("1,3,6,15".into()) });
        assert!(dhcp_note(&args(&["old", "aa:bb:cc:00:11:22", "192.168.10.50"]), None, Some("1,3")).is_some());
        // A lease ending, an unknown action, a request that said nothing, an odd address, options that are not numbers.
        assert!(dhcp_note(&args(&["del", "aa:bb:cc:00:11:22", "192.168.10.50"]), Some("x"), None).is_none());
        assert!(dhcp_note(&args(&["tftp", "1", "2"]), Some("x"), None).is_none());
        assert!(dhcp_note(&args(&["add", "aa:bb:cc:00:11:22", "192.168.10.50"]), None, None).is_none());
        assert!(dhcp_note(&args(&["add", "06-01:23:45:67:89:ab", "192.168.10.50"]), Some("x"), None).is_none());
        assert_eq!(dhcp_note(&args(&["add", "aa:bb:cc:00:11:22", "1.2.3.4"]), Some("x"), Some("1,3; rm -rf /")).unwrap().options, None);
        assert!(dhcp_note(&args(&["add"]), Some("x"), None).is_none());

        let dir = std::env::temp_dir().join(format!("lignite-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sys = Sys::new(Some(dir.clone()), false);
        assert!(take_notes(&sys).is_empty());
        leave_note(&sys, &note).unwrap();
        leave_note(&sys, &DhcpNote { vendor_class: Some("android-dhcp-15".into()), ..dhcp_note(&args(&["add", "aa:bb:cc:00:11:22", "1.2.3.4"]), Some("x"), None).unwrap() }).unwrap();
        std::fs::write(sys.path(&format!("{DHCP_NOTES_DIR}/junk.json")), "{").unwrap();
        let taken = take_notes(&sys);
        assert_eq!(taken.len(), 1, "the newest note for a machine replaces the one before");
        assert_eq!(taken[0].clues().dhcp_vendor.as_deref(), Some("android-dhcp-15"));
        assert!(take_notes(&sys).is_empty(), "notes are cleared away once taken");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
