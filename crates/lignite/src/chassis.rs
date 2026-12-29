//! The sockets on the router's own case: USB, network and video, which of
//! them have something plugged in, and how fast each can go.
//!
//! Everything is read from what the kernel publishes under `/sys`, so
//! nothing is probed and it also works on a directory standing in for the
//! system (`--root`).
//!
//! USB. A controller shows a USB 3 socket twice: as a port of its USB 2 hub
//! and as a port of its USB 3 hub, each naming the other as its `peer`. The
//! two are one socket here, as fast as the faster hub. Where the two hubs
//! belong to different controllers (USB-C sockets that also carry
//! Thunderbolt) there is no `peer`, but the firmware gives both ports the
//! same `location`, and that pairs them too. The firmware says of
//! each port whether it can be reached (`hotplug`), is wired to something
//! inside the case (`hardwired`) or leads nowhere (`not used`); only the
//! first kind is a socket. Ports with no such statement are taken to be
//! sockets. Only the controller's own ports are looked at, so a board whose
//! sockets sit behind a built-in hub (a Raspberry Pi 4's USB 2 side) shows
//! that hub as one socket.
//!
//! Where a socket is on the case is a different matter. Firmware can say
//! (ACPI `_PLD`), and some does, but a Dell OptiPlex 5060 for one reports
//! nearly every port as "top, left, upper". So a position that most sockets
//! share is taken to mean "not filled in" and dropped, and the administrator
//! can say which face a socket is on; that is kept in
//! `/var/lib/lignite/ports.json` together with the model it was said about.

use crate::sys::Sys;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

pub const STATE_FILE: &str = "/var/lib/lignite/ports.json";
/// The faces of a case a socket can be on.
pub const PANELS: [&str; 5] = ["front", "back", "left", "right", "top"];
const USB: &str = "/sys/bus/usb/devices";

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Ports {
    /// The computer, when it says what it is: `Dell Inc. OptiPlex 5060`.
    pub model: Option<String>,
    pub usb: Vec<UsbSocket>,
    pub network: Vec<NetSocket>,
    pub video: Vec<VideoSocket>,
    /// USB devices wired in inside the case, such as a Bluetooth radio.
    pub internal: Vec<UsbDevice>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsbSocket {
    /// The kernel's name for the socket's USB 2 port, or its only port: `usb1-port3`.
    pub id: String,
    /// Every kernel port behind the socket.
    pub ports: Vec<String>,
    /// The fastest the controller can run this socket, in megabits a second.
    /// A controller gives one figure for all its USB 3 ports, so a socket may
    /// itself be slower than this says.
    pub max_mbps: f64,
    pub panel: Option<String>,
    /// Who said so: `you` or `firmware`.
    pub placed_by: Option<&'static str>,
    pub device: Option<UsbDevice>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsbDevice {
    /// The kernel's name for the device: `1-3`.
    pub path: String,
    pub name: String,
    pub vendor: Option<String>,
    /// The speed it is running at.
    pub speed_mbps: f64,
    pub kind: &'static str,
    /// The network interfaces it provides, if it is a network adapter.
    pub interfaces: Vec<String>,
    /// What is plugged into it, if it is a hub.
    pub behind: Vec<UsbDevice>,
    /// A drive or network adapter running at USB 2 speed that says it knows
    /// a newer USB than that: it would probably be faster in a faster socket.
    pub faster_elsewhere: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetSocket {
    pub id: String,
    pub name: String,
    pub driver: Option<String>,
    /// `rj45` for a twisted-pair socket, `sfp` for a cage that takes a module or a direct-attach cable.
    pub socket: Option<&'static str>,
    /// The card it is on: sockets of one card share this.
    pub card: Option<String>,
    pub speed_mbps: Option<u32>,
    pub up: bool,
    pub enabled: bool,
    pub panel: Option<String>,
    pub placed_by: Option<&'static str>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct VideoSocket {
    pub id: String,
    /// `DisplayPort`, `HDMI`, `VGA`, `DVI`.
    pub kind: &'static str,
    pub connected: bool,
    pub panel: Option<String>,
    pub placed_by: Option<&'static str>,
}

/// What the administrator has said about where sockets are.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Placements {
    /// The computer the statements are about. On another one they mean nothing.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub placements: BTreeMap<String, String>,
}

impl Placements {
    pub fn load(sys: &Sys) -> Self {
        sys.read(STATE_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, sys: &Sys) -> std::io::Result<()> {
        sys.mkdir("/var/lib/lignite", 0o755)?;
        sys.write(STATE_FILE, &serde_json::to_string_pretty(self).unwrap_or_default(), 0o644).map(|_| ())
    }

    /// Records where a socket is, or forgets it. Statements about another
    /// computer are dropped first.
    pub fn place(&mut self, model: &Option<String>, id: &str, panel: Option<&str>) {
        if &self.model != model {
            self.placements.clear();
            self.model = model.clone();
        }
        match panel {
            Some(p) => self.placements.insert(id.to_string(), p.to_string()),
            None => self.placements.remove(id),
        };
    }

    fn of(&self, model: &Option<String>, id: &str) -> Option<String> {
        (&self.model == model).then(|| self.placements.get(id).cloned()).flatten()
    }
}

fn text(sys: &Sys, path: &str) -> Option<String> {
    sys.read(path).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn link_name(sys: &Sys, path: &str) -> Option<String> {
    std::fs::read_link(sys.path(path)).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// The number at the end of a name, so that `usb1-port10` sorts after `usb1-port9`.
fn trailing_number(name: &str) -> u32 {
    let digits: String = name.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    digits.chars().rev().collect::<String>().parse().unwrap_or(0)
}

/// What a device is, from the class codes it and its interfaces give.
fn usb_kind(device_class: &str, interfaces: &[(String, String)], has_net: bool) -> &'static str {
    let has = |class: &str| interfaces.iter().any(|(c, _)| c == class);
    if device_class == "09" {
        "hub"
    } else if has_net {
        "network"
    } else if has("08") {
        "storage"
    } else if has("e0") || device_class == "e0" {
        "wireless"
    } else if has("0e") {
        "camera"
    } else if has("07") {
        "printer"
    } else if interfaces.iter().any(|(c, p)| c == "03" && p == "01") {
        "keyboard"
    } else if interfaces.iter().any(|(c, p)| c == "03" && p == "02") {
        "mouse"
    } else if has("03") {
        "input"
    } else if has("01") {
        "audio"
    } else if has("02") || has("0a") {
        "network"
    } else {
        "other"
    }
}

/// One USB device, with what hangs off it if it is a hub. `all` is every
/// name under the kernel's USB directory.
fn usb_device(sys: &Sys, all: &[String], path: &str) -> Option<UsbDevice> {
    let at = |file: &str| text(sys, &format!("{USB}/{path}/{file}"));
    let speed_mbps: f64 = at("speed")?.parse().ok()?;
    let own = format!("{path}:");
    let mut interfaces = vec![];
    let mut nets = vec![];
    for name in all.iter().filter(|n| n.starts_with(&own)) {
        let class = text(sys, &format!("{USB}/{name}/bInterfaceClass")).unwrap_or_default().to_ascii_lowercase();
        let protocol = text(sys, &format!("{USB}/{name}/bInterfaceProtocol")).unwrap_or_default().to_ascii_lowercase();
        interfaces.push((class, protocol));
        nets.extend(sys.list(&format!("{USB}/{name}/net")));
    }
    nets.sort();
    nets.dedup();
    let device_class = at("bDeviceClass").unwrap_or_default().to_ascii_lowercase();
    let kind = usb_kind(&device_class, &interfaces, !nets.is_empty());
    let vendor = at("manufacturer");
    let name = at("product").or_else(|| vendor.clone()).unwrap_or_else(|| match (at("idVendor"), at("idProduct")) {
        (Some(v), Some(p)) => format!("USB device {v}:{p}"),
        _ => "USB device".to_string(),
    });
    // Directly behind a hub: `1-3.2` is behind `1-3`, and `1-3.2.1` behind `1-3.2`.
    let below = format!("{path}.");
    let behind = if kind == "hub" {
        all.iter().filter(|n| n.starts_with(&below) && !n[below.len()..].contains(['.', ':'])).filter_map(|n| usb_device(sys, all, n)).collect()
    } else {
        vec![]
    };
    // A USB 3 device that had to fall back to USB 2 reports version 2.10 or
    // later. So do some plain USB 2 devices, which is why this is only said
    // of the kinds of device where the speed matters and is usually there.
    let version: f64 = at("version").and_then(|v| v.trim().parse().ok()).unwrap_or(0.0);
    let faster_elsewhere = speed_mbps <= 480.0 && version >= 2.1 && matches!(kind, "storage" | "network");
    Some(UsbDevice { path: path.to_string(), name, vendor, speed_mbps, kind, interfaces: nets, behind, faster_elsewhere })
}

/// A port of a controller, as the kernel describes it.
struct RootPort {
    name: String,
    hub_mbps: f64,
    connect: String,
    peer: Option<String>,
    /// The firmware's number for the socket the port belongs to, when it gives one.
    location: Option<u32>,
    place: Option<(String, String, String)>,
    device: Option<String>,
}

fn root_ports(sys: &Sys, all: &[String]) -> Vec<RootPort> {
    let mut ports = vec![];
    let mut hubs: Vec<&String> = all.iter().filter(|n| n.strip_prefix("usb").is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))).collect();
    hubs.sort_by_key(|n| trailing_number(n));
    for hub in hubs {
        let number = &hub[3..];
        let Some(hub_mbps) = text(sys, &format!("{USB}/{hub}/speed")).and_then(|s| s.parse::<f64>().ok()) else { continue };
        let dir = format!("{USB}/{hub}/{number}-0:1.0");
        let mut names: Vec<String> = sys.list(&dir).into_iter().filter(|n| n.starts_with(&format!("{hub}-port"))).collect();
        names.sort_by_key(|n| trailing_number(n));
        for name in names {
            let at = |file: &str| text(sys, &format!("{dir}/{name}/{file}"));
            let place = match (at("physical_location/panel"), at("physical_location/horizontal_position"), at("physical_location/vertical_position")) {
                (Some(p), h, v) if p != "unknown" => Some((p, h.unwrap_or_default(), v.unwrap_or_default())),
                _ => None,
            };
            let child = format!("{number}-{}", trailing_number(&name));
            ports.push(RootPort {
                hub_mbps,
                connect: at("connect_type").unwrap_or_else(|| "unknown".into()),
                peer: link_name(sys, &format!("{dir}/{name}/peer")),
                // Bit 31 says the firmware described the port at all; the rest is the socket's number.
                location: at("location").and_then(|l| u32::from_str_radix(l.trim_start_matches("0x"), 16).ok()).map(|l| l & 0x7fff_ffff).filter(|l| *l != 0),
                place,
                device: all.contains(&child).then_some(child),
                name,
            });
        }
    }
    ports
}

/// Whether a network socket takes a twisted-pair plug or a module, from
/// `ethtool`. A card does not change, so each is asked once.
fn net_socket_kind(sys: &Sys, name: &str) -> Option<&'static str> {
    static KNOWN: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    if let Some(kind) = known.lock().unwrap().get(name) {
        return Some(kind);
    }
    if !sys.exec || !sys.has("ethtool") {
        return None;
    }
    let kind = parse_socket_kind(&sys.run("ethtool", &[name]).stdout)?;
    known.lock().unwrap().insert(name.to_string(), kind);
    Some(kind)
}

/// `Supported ports: [ FIBRE ]` is a cage, `[ TP ]` a twisted-pair socket.
pub fn parse_socket_kind(ethtool: &str) -> Option<&'static str> {
    let line = ethtool.lines().find_map(|l| l.trim().strip_prefix("Supported ports:"))?;
    if line.contains("FIBRE") || line.contains("DA") {
        Some("sfp")
    } else if line.contains("TP") {
        Some("rj45")
    } else {
        None
    }
}

fn video_kind(name: &str) -> Option<&'static str> {
    let kind = name.rsplit_once('-')?.0;
    match kind {
        "DP" => Some("DisplayPort"),
        "HDMI-A" | "HDMI-B" => Some("HDMI"),
        "VGA" => Some("VGA"),
        "DVI-D" | "DVI-I" | "DVI-A" => Some("DVI"),
        // A laptop's own panel and the like are not sockets.
        _ => None,
    }
}

/// Looks at the system's sockets.
pub fn read(sys: &Sys, placed: &Placements) -> Ports {
    let model = crate::plugins::os::detect(sys).hardware;
    let all = sys.list(USB);
    let roots = root_ports(sys, &all);

    // A position most reachable ports share is one the firmware never filled in.
    let reachable: Vec<&RootPort> = roots.iter().filter(|p| !matches!(p.connect.as_str(), "hardwired" | "not used")).collect();
    let mut counts: HashMap<&(String, String, String), usize> = HashMap::new();
    for p in &reachable {
        if let Some(place) = &p.place {
            *counts.entry(place).or_default() += 1;
        }
    }
    let filler = counts.into_iter().filter(|(_, n)| reachable.len() >= 3 && *n * 2 > reachable.len()).map(|(place, _)| place.clone()).next();
    let firmware_panel = |p: &RootPort| p.place.as_ref().filter(|place| Some(*place) != filler.as_ref()).map(|(panel, _, _)| panel.clone()).filter(|panel| PANELS.contains(&panel.as_str()));
    let place = |id: &str, firmware: Option<String>| match placed.of(&model, id) {
        Some(panel) => (Some(panel), Some("you")),
        None => match firmware {
            Some(panel) => (Some(panel), Some("firmware")),
            None => (None, None),
        },
    };

    let (mut usb, mut internal) = (vec![], vec![]);
    let mut taken: Vec<&str> = vec![];
    for port in &roots {
        if taken.contains(&port.name.as_str()) || port.connect == "not used" {
            continue;
        }
        let usable = |p: &&RootPort| p.name != port.name && p.connect != "not used" && !taken.contains(&p.name.as_str());
        let peer = port.peer.as_ref().and_then(|name| roots.iter().find(|p| &p.name == name)).or_else(|| {
            // No peer named: the one other port, of another hub, with the same socket number.
            let location = port.location?;
            let mut same = roots.iter().filter(usable).filter(|p| p.peer.is_none() && p.location == Some(location));
            same.next().filter(|p| p.hub_mbps != port.hub_mbps && same.next().is_none())
        });
        let mut pair = vec![port];
        pair.extend(peer);
        taken.extend(pair.iter().map(|p| p.name.as_str()));
        // The slower port names the socket, so the name stays the same whichever hub is listed first.
        pair.sort_by(|a, b| a.hub_mbps.total_cmp(&b.hub_mbps));
        // A USB 3 hub is two hubs, one on each half of the socket: one device here, the faster, with what hangs off both.
        let mut found: Vec<UsbDevice> = pair.iter().rev().filter_map(|p| p.device.as_ref()).filter_map(|path| usb_device(sys, &all, path)).collect();
        let device = (!found.is_empty()).then(|| {
            let mut first = found.remove(0);
            if first.kind == "hub" {
                first.behind.extend(found.into_iter().filter(|d| d.kind == "hub").flat_map(|d| d.behind));
            }
            first
        });
        if pair.iter().any(|p| p.connect == "hardwired") {
            internal.extend(device);
            continue;
        }
        let id = pair[0].name.clone();
        let (panel, placed_by) = place(&id, pair.iter().find_map(|p| firmware_panel(p)));
        usb.push(UsbSocket { ports: pair.iter().map(|p| p.name.clone()).collect(), max_mbps: pair.iter().map(|p| p.hub_mbps).fold(0.0, f64::max), panel, placed_by, device, id });
    }

    let network = crate::telemetry::physical_interfaces(sys)
        .into_iter()
        // A radio has no socket, and a USB adapter is shown on the USB socket it is plugged into.
        .filter(|nic| !sys.exists(&format!("/sys/class/net/{}/wireless", nic.name)) && !sys.exists(&format!("/sys/class/net/{}/phy80211", nic.name)))
        .filter_map(|nic| {
            let device = link_name(sys, &format!("/sys/class/net/{}/device", nic.name))?;
            // A PCI address is `0000:01:00.0`; a USB interface is `2-3:1.0`.
            let card = (device.matches(':').count() == 2).then(|| device.rsplit_once('.').map_or(device.clone(), |(card, _)| card.to_string()))?;
            let id = format!("net:{}", nic.name);
            let (panel, placed_by) = place(&id, None);
            Some(NetSocket { socket: net_socket_kind(sys, &nic.name), card: Some(card), driver: nic.driver, speed_mbps: nic.speed_mbps, up: nic.up, enabled: nic.enabled, panel, placed_by, name: nic.name, id })
        })
        .collect();

    let video = sys
        .list("/sys/class/drm")
        .into_iter()
        .filter_map(|entry| {
            let name = entry.split_once('-').filter(|(card, _)| card.starts_with("card"))?.1.to_string();
            let kind = video_kind(&name)?;
            let id = format!("video:{name}");
            let (panel, placed_by) = place(&id, None);
            Some(VideoSocket { kind, connected: text(sys, &format!("/sys/class/drm/{entry}/status")).as_deref() == Some("connected"), panel, placed_by, id })
        })
        .collect();

    Ports { model, usb, network, video, internal }
}

impl Ports {
    /// Whether there is a socket of this name.
    pub fn has(&self, id: &str) -> bool {
        self.usb.iter().any(|s| s.id == id) || self.network.iter().any(|s| s.id == id) || self.video.iter().any(|s| s.id == id)
    }
}

/// An invented small desktop for demo mode: four sockets on the front, the
/// rest on the back, with a few things plugged in.
pub fn demo(placed: &Placements) -> Ports {
    let model = Some("Demo small-form-factor desktop".to_string());
    let place = |id: &str, default: Option<&str>| match placed.of(&model, id) {
        Some(panel) => (Some(panel), Some("you")),
        None => (default.map(str::to_string), default.map(|_| "firmware")),
    };
    let device = |path: &str, name: &str, vendor: &str, speed: f64, kind: &'static str| UsbDevice { path: path.into(), name: name.into(), vendor: Some(vendor.into()), speed_mbps: speed, kind, ..Default::default() };
    let usb_socket = |n: u32, peer: Option<u32>, max: f64, default: Option<&str>, device: Option<UsbDevice>| {
        let id = format!("usb1-port{n}");
        let (panel, placed_by) = place(&id, default);
        UsbSocket { ports: std::iter::once(id.clone()).chain(peer.map(|p| format!("usb2-port{p}"))).collect(), max_mbps: max, panel, placed_by, device, id }
    };
    let mut tether = device("1-3", "USB 10/100/1000 LAN", "Realtek", 480.0, "network");
    tether.interfaces = vec!["enx00e04c680001".into()];
    tether.faster_elsewhere = true;
    let mut hub = device("1-9", "4-Port USB 2.0 Hub", "Generic", 480.0, "hub");
    hub.behind = vec![device("1-9.1", "USB Keyboard", "Logitech", 1.5, "keyboard"), device("1-9.2", "USB Receiver", "Logitech", 12.0, "mouse")];
    let usb = vec![
        usb_socket(2, Some(2), 10_000.0, Some("front"), None),
        usb_socket(1, Some(6), 10_000.0, None, None),
        usb_socket(3, None, 480.0, None, Some(tether)),
        usb_socket(5, None, 480.0, None, None),
        usb_socket(6, Some(1), 10_000.0, None, Some(device("2-1", "Portable SSD T7", "Samsung", 10_000.0, "storage"))),
        usb_socket(8, Some(8), 10_000.0, None, None),
        usb_socket(9, None, 480.0, None, Some(hub)),
        usb_socket(10, Some(5), 10_000.0, None, None),
        usb_socket(11, None, 480.0, None, None),
        usb_socket(12, Some(7), 10_000.0, None, None),
    ];
    let net = |name: &str, driver: &str, socket: &'static str, card: &str, speed: Option<u32>| {
        let id = format!("net:{name}");
        let (panel, placed_by) = place(&id, None);
        NetSocket { name: name.into(), driver: Some(driver.into()), socket: Some(socket), card: Some(card.into()), speed_mbps: speed, up: speed.is_some(), enabled: speed.is_some(), panel, placed_by, id }
    };
    let network = vec![
        net("eno1", "e1000e", "rj45", "0000:00:1f", None),
        net("enp1s0f0", "ixgbe", "sfp", "0000:01:00", Some(10_000)),
        net("enp1s0f1", "ixgbe", "sfp", "0000:01:00", Some(10_000)),
    ];
    let screen = |name: &str, connected: bool| {
        let id = format!("video:{name}");
        let (panel, placed_by) = place(&id, None);
        VideoSocket { kind: "DisplayPort", connected, panel, placed_by, id }
    };
    let video = vec![screen("DP-1", false), screen("DP-2", false)];
    let internal = vec![device("1-14", "Bluetooth radio", "Intel", 12.0, "wireless")];
    Ports { model, usb, network, video, internal }
}

/// The speed of a USB link in words: `480 Mb/s`, `5 Gb/s`.
pub fn speed_words(mbps: f64) -> String {
    if mbps >= 1000.0 {
        let g = mbps / 1000.0;
        if g.fract() == 0.0 { format!("{g:.0} Gb/s") } else { format!("{g:.1} Gb/s") }
    } else if mbps.fract() == 0.0 {
        format!("{mbps:.0} Mb/s")
    } else {
        format!("{mbps:.1} Mb/s")
    }
}

/// The sockets as a table, for `lignite ports`.
pub fn table(ports: &Ports) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "Computer:  {}", ports.model.as_deref().unwrap_or("unknown"));
    let face = |panel: &Option<String>, by: Option<&str>| match (panel, by) {
        (Some(p), Some("you")) => format!("{p} (you said)"),
        (Some(p), _) => format!("{p} (firmware says)"),
        (None, _) => "not known".to_string(),
    };
    let _ = writeln!(s, "\nUSB sockets");
    let _ = writeln!(s, "  {:<14} {:<12} {:<22} PLUGGED IN", "SOCKET", "UP TO", "ON THE");
    for u in &ports.usb {
        let plugged = match &u.device {
            Some(d) => format!("{} at {}{}", d.name, speed_words(d.speed_mbps), if d.faster_elsewhere { "  (may be faster in a USB 3 socket)" } else { "" }),
            None => "nothing".to_string(),
        };
        let _ = writeln!(s, "  {:<14} {:<12} {:<22} {}", u.id, speed_words(u.max_mbps), face(&u.panel, u.placed_by), plugged);
        for d in u.device.iter().flat_map(|d| &d.behind) {
            let _ = writeln!(s, "  {:<14} {:<12} {:<22}   behind it: {} at {}", "", "", "", d.name, speed_words(d.speed_mbps));
        }
    }
    if !ports.network.is_empty() {
        let _ = writeln!(s, "\nNetwork sockets");
        let _ = writeln!(s, "  {:<14} {:<12} {:<22} LINK", "INTERFACE", "KIND", "ON THE");
        for n in &ports.network {
            let link = match (n.enabled, n.up, n.speed_mbps) {
                (false, _, _) => "switched off".to_string(),
                (true, true, Some(m)) => format!("up at {}", speed_words(m as f64)),
                (true, true, None) => "up".to_string(),
                (true, false, _) => "nothing connected".to_string(),
            };
            let kind = match n.socket { Some("sfp") => "module cage", Some("rj45") => "RJ45", _ => "-" };
            let _ = writeln!(s, "  {:<14} {:<12} {:<22} {}", n.name, kind, face(&n.panel, n.placed_by), link);
        }
    }
    if !ports.video.is_empty() {
        let _ = writeln!(s, "\nVideo sockets");
        for v in &ports.video {
            let _ = writeln!(s, "  {:<14} {:<12} {:<22} {}", v.id.trim_start_matches("video:"), v.kind, face(&v.panel, v.placed_by), if v.connected { "a screen is connected" } else { "nothing connected" });
        }
    }
    if !ports.internal.is_empty() {
        let _ = writeln!(s, "\nInside the case");
        for d in &ports.internal {
            let _ = writeln!(s, "  {} at {}", d.name, speed_words(d.speed_mbps));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fake(Sys, std::path::PathBuf);
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    impl Fake {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("lignite-chassis-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Fake(Sys::new(Some(dir.clone()), false), dir)
        }
        fn file(&self, path: &str, content: &str) {
            let full = self.0.path(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, content).unwrap();
        }
        fn link(&self, path: &str, target: &str) {
            let full = self.0.path(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            symlink(target, full).unwrap();
        }
        fn hub(&self, n: u32, speed: &str) {
            self.file(&format!("{USB}/usb{n}/speed"), speed);
        }
        /// A controller port as the firmware describes it.
        fn port(&self, hub: u32, n: u32, connect: &str, peer: Option<&str>, place: (&str, &str, &str)) {
            let dir = format!("{USB}/usb{hub}/{hub}-0:1.0/usb{hub}-port{n}");
            self.file(&format!("{dir}/connect_type"), connect);
            self.file(&format!("{dir}/physical_location/panel"), place.0);
            self.file(&format!("{dir}/physical_location/horizontal_position"), place.1);
            self.file(&format!("{dir}/physical_location/vertical_position"), place.2);
            if let Some(peer) = peer {
                self.link(&format!("{dir}/peer"), &format!("../../../usbX/X-0:1.0/{peer}"));
            }
        }
        fn device(&self, path: &str, speed: &str, version: &str, product: &str, class: &str, interfaces: &[(&str, &str)]) {
            self.file(&format!("{USB}/{path}/speed"), speed);
            self.file(&format!("{USB}/{path}/version"), version);
            self.file(&format!("{USB}/{path}/product"), product);
            self.file(&format!("{USB}/{path}/bDeviceClass"), class);
            for (i, (class, protocol)) in interfaces.iter().enumerate() {
                self.file(&format!("{USB}/{path}:1.{i}/bInterfaceClass"), class);
                self.file(&format!("{USB}/{path}:1.{i}/bInterfaceProtocol"), protocol);
            }
        }
    }

    #[test]
    fn halves_on_two_controllers_are_paired_by_the_socket_number_they_share() {
        // A laptop's USB-C sockets: USB 3 on one controller, USB 2 on another, no peer named.
        let f = Fake::new("location");
        f.hub(2, "20000\n");
        f.hub(3, "480\n");
        let filler = ("top", "left", "upper");
        for (hub, n, location) in [(2, 1, "0x80000021"), (2, 2, "0x80000022"), (2, 3, "0x80000023"), (3, 1, "0x80000021"), (3, 6, "0x80000022"), (3, 3, "0x80000023"), (3, 11, "0x00000000"), (3, 12, "0x00000000")] {
            f.port(hub, n, "hotplug", None, filler);
            f.file(&format!("{USB}/usb{hub}/{hub}-0:1.0/usb{hub}-port{n}/location"), location);
        }
        // A dock: its USB 3 hub on one half of the socket, its USB 2 hub on the other.
        f.device("2-3", "10000\n", " 3.20\n", "USB3.0 Hub\n", "09\n", &[("09", "00")]);
        f.device("2-3.1", "5000\n", " 3.20\n", "Network adapter\n", "00\n", &[("ff", "00")]);
        f.device("3-3", "480\n", " 2.10\n", "USB2.0 Hub\n", "09\n", &[("09", "00")]);
        f.device("3-3.2", "1.5\n", " 2.00\n", "Keyboard\n", "00\n", &[("03", "01")]);
        let ports = read(&f.0, &Placements::default());
        assert_eq!(ports.usb.iter().map(|s| (s.id.as_str(), s.ports.len(), s.max_mbps)).collect::<Vec<_>>(), [("usb3-port1", 2, 20_000.0), ("usb3-port6", 2, 20_000.0), ("usb3-port3", 2, 20_000.0), ("usb3-port11", 1, 480.0), ("usb3-port12", 1, 480.0)]);
        let dock = ports.usb[2].device.clone().unwrap();
        assert_eq!((dock.name.as_str(), dock.speed_mbps), ("USB3.0 Hub", 10_000.0));
        assert_eq!(dock.behind.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Network adapter", "Keyboard"]);
    }

    /// The ports of a Dell OptiPlex 5060, as its firmware reported them on 2026-12-29.
    fn optiplex(name: &str) -> Fake {
        let f = Fake::new(name);
        f.file("/sys/class/dmi/id/sys_vendor", "Dell Inc.\n");
        f.file("/sys/class/dmi/id/product_name", "OptiPlex 5060\n");
        f.hub(1, "480\n");
        f.hub(2, "10000\n");
        let filler = ("top", "left", "upper");
        for (n, connect, peer) in [(1, "hotplug", Some("usb2-port6")), (3, "hotplug", None), (4, "hardwired", None), (5, "hotplug", None), (6, "hotplug", Some("usb2-port1")), (7, "not used", None), (8, "hotplug", Some("usb2-port8")), (9, "hotplug", None), (10, "hotplug", Some("usb2-port5")), (11, "hotplug", None), (12, "hotplug", Some("usb2-port7")), (13, "hardwired", None), (14, "hardwired", None), (15, "not used", None), (16, "not used", None)] {
            f.port(1, n, connect, peer, filler);
        }
        f.port(1, 2, "hotplug", Some("usb2-port2"), ("front", "left", "center"));
        for (n, connect, peer) in [(1, "hotplug", Some("usb1-port6")), (3, "not used", None), (4, "not used", None), (5, "hotplug", Some("usb1-port10")), (6, "hotplug", Some("usb1-port1")), (7, "hotplug", Some("usb1-port12")), (8, "hotplug", Some("usb1-port8")), (9, "not used", None), (10, "not used", None)] {
            f.port(2, n, connect, peer, filler);
        }
        f.port(2, 2, "hotplug", Some("usb1-port2"), ("front", "left", "center"));
        f
    }

    #[test]
    fn a_usb_3_socket_is_one_socket_and_ports_that_lead_nowhere_are_none() {
        let f = optiplex("pairs");
        let ports = read(&f.0, &Placements::default());
        assert_eq!(ports.model.as_deref(), Some("Dell Inc. OptiPlex 5060"));
        let ids: Vec<&str> = ports.usb.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["usb1-port1", "usb1-port2", "usb1-port3", "usb1-port5", "usb1-port6", "usb1-port8", "usb1-port9", "usb1-port10", "usb1-port11", "usb1-port12"]);
        let fast: Vec<&str> = ports.usb.iter().filter(|s| s.max_mbps == 10_000.0).map(|s| s.id.as_str()).collect();
        assert_eq!(fast, ["usb1-port1", "usb1-port2", "usb1-port6", "usb1-port8", "usb1-port10", "usb1-port12"]);
        assert_eq!(ports.usb.iter().filter(|s| s.max_mbps == 480.0).count(), 4);
        assert_eq!(ports.usb[0].ports, ["usb1-port1", "usb2-port6"]);
        assert!(ports.usb.iter().all(|s| s.device.is_none()) && ports.internal.is_empty());
    }

    #[test]
    fn a_position_most_sockets_share_is_not_a_position() {
        let f = optiplex("filler");
        let mut placed = Placements::default();
        let ports = read(&f.0, &placed);
        // Fifteen ports say "top"; only the one that says otherwise is believed.
        let known: Vec<(&str, &str, &str)> = ports.usb.iter().filter_map(|s| Some((s.id.as_str(), s.panel.as_deref()?, s.placed_by?))).collect();
        assert_eq!(known, [("usb1-port2", "front", "firmware")]);

        // What the administrator says wins, and is about this computer only.
        placed.place(&ports.model, "usb1-port3", Some("back"));
        placed.place(&ports.model, "usb1-port2", Some("back"));
        let ports = read(&f.0, &placed);
        let of = |id: &str| ports.usb.iter().find(|s| s.id == id).map(|s| (s.panel.clone(), s.placed_by)).unwrap();
        assert_eq!(of("usb1-port3"), (Some("back".into()), Some("you")));
        assert_eq!(of("usb1-port2"), (Some("back".into()), Some("you")));
        placed.place(&ports.model, "usb1-port2", None);
        assert_eq!(read(&f.0, &placed).usb[1].panel.as_deref(), Some("front"));
        placed.place(&Some("Another computer".into()), "usb1-port9", Some("front"));
        assert_eq!(placed.placements.len(), 1, "moving to another computer forgets the old one's sockets");
        assert_eq!(read(&f.0, &placed).usb.iter().filter(|s| s.placed_by == Some("you")).count(), 0);

        placed.save(&f.0).unwrap();
        assert_eq!(Placements::load(&f.0), placed);
    }

    #[test]
    fn what_is_plugged_in_is_named_with_its_speed_and_what_hangs_off_a_hub() {
        let f = optiplex("devices");
        // A gigabit adapter in a USB 2 socket, a drive in a fast one, a hub with a keyboard, and the radio inside.
        f.device("1-3", "480\n", " 2.10\n", "USB 10/100/1000 LAN\n", "00\n", &[("ff", "00")]);
        f.file(&format!("{USB}/1-3:1.0/net/enx00e04c680001/address"), "00:e0:4c:68:00:01\n");
        f.device("2-1", "5000\n", " 3.20\n", "Portable SSD\n", "00\n", &[("08", "50")]);
        f.device("1-9", "480\n", " 2.00\n", "USB 2.0 Hub\n", "09\n", &[("09", "00")]);
        f.device("1-9.1", "1.5\n", " 2.00\n", "USB Keyboard\n", "00\n", &[("03", "01")]);
        f.device("1-9.1.4", "12\n", " 2.00\n", "Not directly behind the hub\n", "00\n", &[("03", "02")]);
        f.device("1-14", "12\n", " 2.00\n", "Bluetooth radio\n", "e0\n", &[("e0", "01")]);
        f.device("1-11", "480\n", " 2.10\n", "Phone\n", "00\n", &[("ff", "00")]);
        let ports = read(&f.0, &Placements::default());
        let at = |id: &str| ports.usb.iter().find(|s| s.id == id).and_then(|s| s.device.clone());

        let lan = at("usb1-port3").unwrap();
        assert_eq!((lan.kind, lan.speed_mbps, lan.interfaces.as_slice()), ("network", 480.0, &["enx00e04c680001".to_string()][..]));
        assert!(lan.faster_elsewhere, "a gigabit adapter held to USB 2 speed is worth pointing out");
        // The drive is on the USB 3 half of its socket, which is still the one socket.
        let drive = at("usb1-port6").unwrap();
        assert_eq!((drive.kind, drive.speed_mbps, drive.faster_elsewhere), ("storage", 5000.0, false));
        let hub = at("usb1-port9").unwrap();
        assert_eq!(hub.kind, "hub");
        assert_eq!(hub.behind.iter().map(|d| (d.name.as_str(), d.kind, d.speed_mbps)).collect::<Vec<_>>(), [("USB Keyboard", "keyboard", 1.5)]);
        // Version 2.10 alone says little: only drives and network adapters are flagged.
        assert!(!at("usb1-port11").unwrap().faster_elsewhere);
        assert_eq!(ports.internal.iter().map(|d| (d.name.as_str(), d.kind)).collect::<Vec<_>>(), [("Bluetooth radio", "wireless")]);

        let listing = table(&ports);
        assert!(listing.contains("usb1-port3") && listing.contains("USB 10/100/1000 LAN at 480 Mb/s  (may be faster in a USB 3 socket)"), "{listing}");
        assert!(listing.contains("behind it: USB Keyboard at 1.5 Mb/s") && listing.contains("Inside the case") && listing.contains("front (firmware says)"), "{listing}");
    }

    #[test]
    fn network_and_video_sockets_are_the_ones_with_a_socket() {
        let f = Fake::new("net");
        for (name, device) in [("eno1", "../../../0000:00:1f.6"), ("enp1s0f0np0", "../../../0000:01:00.0"), ("enp1s0f1np1", "../../../0000:01:00.1"), ("enx00e04c680001", "../../../1-3:1.0"), ("wlan0", "../../../0000:00:14.3")] {
            f.link(&format!("/sys/class/net/{name}/device"), device);
            // The kernel's links lead to the device itself.
            f.file(&format!("/sys/{}/vendor", device.trim_start_matches("../../../")), "");
            f.file(&format!("/sys/class/net/{name}/operstate"), if name == "enp1s0f0np0" { "up\n" } else { "down\n" });
            f.file(&format!("/sys/class/net/{name}/flags"), if name == "enp1s0f0np0" { "0x1003\n" } else { "0x1002\n" });
        }
        f.file("/sys/class/net/enp1s0f0np0/speed", "10000\n");
        f.file("/sys/class/net/wlan0/wireless/placeholder", "");
        f.file("/sys/class/net/br0/operstate", "up\n");
        for (entry, status) in [("card0", ""), ("card0-DP-1", "disconnected\n"), ("card0-DP-2", "connected\n"), ("card0-HDMI-A-1", "disconnected\n"), ("card0-eDP-1", "connected\n"), ("renderD128", "")] {
            f.file(&format!("/sys/class/drm/{entry}/status"), status);
        }
        let ports = read(&f.0, &Placements::default());
        // The radio has no socket, the USB adapter belongs to its USB socket, the bridge is not hardware.
        assert_eq!(ports.network.iter().map(|n| (n.name.as_str(), n.card.as_deref().unwrap(), n.up, n.speed_mbps)).collect::<Vec<_>>(), [("eno1", "0000:00:1f", false, None), ("enp1s0f0np0", "0000:01:00", true, Some(10_000)), ("enp1s0f1np1", "0000:01:00", false, None)]);
        assert_eq!(ports.video.iter().map(|v| (v.id.as_str(), v.kind, v.connected)).collect::<Vec<_>>(), [("video:DP-1", "DisplayPort", false), ("video:DP-2", "DisplayPort", true), ("video:HDMI-A-1", "HDMI", false)]);
        assert!(ports.has("net:eno1") && ports.has("video:DP-2") && !ports.has("net:wlan0") && !ports.has("usb1-port1"));
        assert_eq!(parse_socket_kind("Settings for enp1s0f0np0:\n\tSupported ports: [ FIBRE ]\n"), Some("sfp"));
        assert_eq!(parse_socket_kind("Settings for eno1:\n\tSupported ports: [ TP ]\n"), Some("rj45"));
        assert_eq!(parse_socket_kind("Settings for x:\n\tSupported ports: [ ]\n"), None);
    }

    #[test]
    fn speeds_read_as_people_say_them() {
        assert_eq!([1.5, 12.0, 480.0, 5000.0, 10_000.0, 2500.0].map(speed_words), ["1.5 Mb/s", "12 Mb/s", "480 Mb/s", "5 Gb/s", "10 Gb/s", "2.5 Gb/s"]);
    }

    #[test]
    fn the_demo_computer_has_sockets_of_every_kind() {
        let mut placed = Placements::default();
        let ports = demo(&placed);
        assert_eq!((ports.usb.len(), ports.network.len(), ports.video.len(), ports.internal.len()), (10, 3, 2, 1));
        assert_eq!(ports.usb.iter().filter(|s| s.panel.is_some()).count(), 1);
        placed.place(&ports.model, "usb1-port3", Some("back"));
        placed.place(&ports.model, "net:eno1", Some("back"));
        let ports = demo(&placed);
        assert_eq!(ports.usb.iter().find(|s| s.id == "usb1-port3").unwrap().placed_by, Some("you"));
        assert_eq!(ports.network[0].panel.as_deref(), Some("back"));
    }
}
