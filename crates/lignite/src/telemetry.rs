//! Observed state: what the machine reports, as opposed to what the
//! configuration asks for. Everything here is read-only.

use crate::apply;
use crate::sys::{now, Sys};
use lignite_core::config::{Config, ZoneKind};
use lignite_core::net::parse_ipv4;
use lignite_core::render;
use rand::Rng;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

const HISTORY: usize = 120;
const LEASES_PATH: &str = "/var/lib/misc/dnsmasq.leases";
const EVE_PATH: &str = "/var/log/suricata/eve.json";

#[derive(Clone, Copy, Default)]
struct Sample {
    rx: u64,
    tx: u64,
    rx_bps: f64,
    tx_bps: f64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub time: u64,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// The length of one point of the last hour, and how many make the hour.
pub const HOUR_STEP_SECS: u64 = 30;
const HOUR_POINTS: usize = 120;

/// What the router was doing over one half minute.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourPoint {
    /// When the half minute began, in Unix seconds.
    pub time: u64,
    /// Upstream traffic: the average rate, and the highest two-second rate.
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_peak_bps: f64,
    pub tx_peak_bps: f64,
    pub load1: f64,
    pub mem_used_kb: u64,
    pub swap_used_kb: u64,
}

/// One reading, as taken every couple of seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub load1: f64,
    pub mem_used_kb: u64,
    pub swap_used_kb: u64,
}

/// The last hour, kept as one point per half minute. It lives in memory
/// only: a restart of the service starts it afresh.
#[derive(Default)]
pub struct Hour {
    pub points: VecDeque<HourPoint>,
    /// The half minute being filled: its number, and the readings so far.
    current: Option<(u64, Vec<Reading>)>,
}

impl Hour {
    /// Takes in a reading. True when that finished a half minute, so there is a new point.
    pub fn record(&mut self, time: u64, reading: Reading) -> bool {
        let slot = time / HOUR_STEP_SECS;
        let mut finished = false;
        if let Some((filling, readings)) = self.current.take_if(|(filling, _)| *filling != slot) {
            let n = readings.len().max(1) as f64;
            let mean = |f: fn(&Reading) -> f64| readings.iter().map(f).sum::<f64>() / n;
            let peak = |f: fn(&Reading) -> f64| readings.iter().map(f).fold(0.0, f64::max);
            self.points.push_back(HourPoint {
                time: filling * HOUR_STEP_SECS,
                rx_bps: mean(|r| r.rx_bps),
                tx_bps: mean(|r| r.tx_bps),
                rx_peak_bps: peak(|r| r.rx_bps),
                tx_peak_bps: peak(|r| r.tx_bps),
                load1: mean(|r| r.load1),
                mem_used_kb: mean(|r| r.mem_used_kb as f64) as u64,
                swap_used_kb: mean(|r| r.swap_used_kb as f64) as u64,
            });
            finished = true;
        }
        // Points older than the hour go, also across a gap in which nothing was read.
        let oldest = (slot * HOUR_STEP_SECS).saturating_sub(HOUR_POINTS as u64 * HOUR_STEP_SECS);
        while self.points.front().is_some_and(|p| p.time < oldest) || self.points.len() > HOUR_POINTS {
            self.points.pop_front();
        }
        self.current.get_or_insert_with(|| (slot, vec![])).1.push(reading);
        finished
    }
}

/// Interface byte counters sampled on a timer, turned into rates.
pub struct Telemetry {
    demo: bool,
    last: Option<Instant>,
    samples: HashMap<String, Sample>,
    pub history: VecDeque<HistoryPoint>,
    pub hour: Hour,
}

impl Telemetry {
    pub fn new(demo: bool) -> Self {
        let mut hour = Hour::default();
        if demo {
            // An invented hour, so the graphs have something to show off the router.
            let mut rng = rand::thread_rng();
            let (mem, load) = (used_memory(), load_averages(&std::fs::read_to_string("/proc/loadavg").unwrap_or_default())[0]);
            let start = now() / HOUR_STEP_SECS * HOUR_STEP_SECS - HOUR_POINTS as u64 * HOUR_STEP_SECS;
            let (mut rx, mut tx) = (9.0e7, 2.5e7);
            for i in 0..HOUR_POINTS as u64 {
                rx = (rx * rng.gen_range(0.8..1.25_f64)).clamp(1.5e7, 2.2e8);
                tx = (tx * rng.gen_range(0.8..1.25_f64)).clamp(4.0e6, 7.0e7);
                hour.points.push_back(HourPoint { time: start + i * HOUR_STEP_SECS, rx_bps: rx, tx_bps: tx, rx_peak_bps: rx * 1.3, tx_peak_bps: tx * 1.3, load1: (load * rng.gen_range(0.6..1.4)).max(0.02), mem_used_kb: (mem.0 as f64 * rng.gen_range(0.97..1.03)) as u64, swap_used_kb: mem.1 });
            }
        }
        Self { demo, last: None, samples: HashMap::new(), history: VecDeque::new(), hour }
    }

    /// Reads the counters. True when that completed a point of the last hour.
    pub fn sample(&mut self, sys: &Sys, cfg: &Config) -> bool {
        let elapsed = self.last.map(|t| t.elapsed().as_secs_f64()).filter(|s| *s > 0.0);
        self.last = Some(Instant::now());
        let mut wan = (0.0, 0.0);
        for z in cfg.zones() {
            let prev = self.samples.get(&z.ifname).copied();
            let (rx, tx) = if self.demo {
                // Invented traffic so the console can be explored off the router.
                let p = prev.unwrap_or_default();
                let mut rng = rand::thread_rng();
                let scale = if z.kind == ZoneKind::Wan { 6.0e7 } else { 2.0e7 };
                (p.rx + (rng.gen_range(0.2..1.0) * scale) as u64, p.tx + (rng.gen_range(0.05..0.3) * scale) as u64)
            } else {
                let read = |name: &str| sys.read(&format!("/sys/class/net/{}/statistics/{name}", z.ifname)).and_then(|t| t.trim().parse::<u64>().ok());
                match (read("rx_bytes"), read("tx_bytes")) {
                    (Some(rx), Some(tx)) => (rx, tx),
                    _ => {
                        self.samples.remove(&z.ifname);
                        continue;
                    }
                }
            };
            let mut s = Sample { rx, tx, ..Sample::default() };
            if let (Some(p), Some(secs)) = (prev, elapsed) {
                // A counter that went backwards means the interface was recreated.
                s.rx_bps = rx.saturating_sub(p.rx) as f64 * 8.0 / secs;
                s.tx_bps = tx.saturating_sub(p.tx) as f64 * 8.0 / secs;
            }
            if z.kind == ZoneKind::Wan {
                wan.0 += s.rx_bps;
                wan.1 += s.tx_bps;
            }
            self.samples.insert(z.ifname, s);
        }
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(HistoryPoint { time: now(), rx_bps: wan.0, tx_bps: wan.1 });
        let (mem_used_kb, swap_used_kb) = used_memory();
        let load1 = load_averages(&std::fs::read_to_string("/proc/loadavg").unwrap_or_default())[0];
        self.hour.record(now(), Reading { rx_bps: wan.0, tx_bps: wan.1, load1, mem_used_kb, swap_used_kb })
    }
}

/// Memory and swap in use, in kB: the total less what is still available.
fn used_memory() -> (u64, u64) {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let value = |key: &str| proc_value(&meminfo, key);
    (value("MemTotal:").saturating_sub(value("MemAvailable:")), value("SwapTotal:").saturating_sub(value("SwapFree:")))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub hostname: String,
    pub version: &'static str,
    pub uptime_secs: u64,
    /// Load averages over the last 1, 5 and 15 minutes: the number of tasks
    /// running or waiting to run. Compare with `cpu_count`.
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub mem_total_kb: u64,
    /// What programs could still get without swapping (the kernel's estimate).
    pub mem_available_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
    pub cpu_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterfaceStatus {
    pub zone: String,
    pub kind: &'static str,
    pub ifname: String,
    pub present: bool,
    pub up: bool,
    pub speed_mbps: Option<u32>,
    pub mac: Option<String>,
    pub addresses: Vec<String>,
    /// Public (global) IPv6 addresses, with prefix length. Empty when IPv6
    /// is off, or the provider has not handed anything out yet.
    pub addresses6: Vec<String>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// The metric of the default route through this interface right now, when
    /// there is one. Among upstream networks the lowest carries the traffic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_metric: Option<u32>,
}

#[derive(Serialize)]
pub struct ServiceStatus {
    pub unit: String,
    pub wanted: bool,
    pub active: bool,
}

#[derive(Clone, Serialize)]
pub struct Lease {
    pub mac: String,
    pub address: String,
    pub hostname: Option<String>,
    pub expires: u64,
    pub zone: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyStatus {
    pub generation: Option<u64>,
    pub applied: bool,
    pub pending_confirm: Option<PendingConfirm>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingConfirm {
    pub seconds_left: u64,
    pub previous_generation: u64,
}

pub fn apply_status(sys: &Sys) -> ApplyStatus {
    let state = apply::load_state(sys);
    ApplyStatus {
        generation: state.generation,
        applied: state.applied,
        pending_confirm: state.pending.map(|p| PendingConfirm { seconds_left: p.deadline.saturating_sub(now()), previous_generation: p.previous_generation }),
    }
}

#[derive(Serialize)]
pub struct Status {
    pub system: SystemInfo,
    pub interfaces: Vec<InterfaceStatus>,
    pub services: Vec<ServiceStatus>,
    pub leases: Vec<Lease>,
    pub history: Vec<HistoryPoint>,
    pub apply: ApplyStatus,
}

/// The three load averages at the start of `/proc/loadavg`.
fn load_averages(text: &str) -> [f64; 3] {
    let mut fields = text.split_whitespace().map(|f| f.parse().unwrap_or(0.0));
    [fields.next().unwrap_or(0.0), fields.next().unwrap_or(0.0), fields.next().unwrap_or(0.0)]
}

fn proc_value(text: &str, key: &str) -> u64 {
    text.lines().find_map(|l| l.strip_prefix(key)).and_then(|rest| rest.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn sysfs(sys: &Sys, ifname: &str, attr: &str) -> Option<String> {
    sys.read(&format!("/sys/class/net/{ifname}/{attr}")).map(|t| t.trim().to_string())
}

/// IPv4 addresses per interface, from `ip -j -4 addr show`.
fn addresses(sys: &Sys) -> HashMap<String, Vec<String>> {
    parse_addresses(&sys.run("ip", &["-j", "-4", "addr", "show"]).stdout)
}

/// Public IPv6 addresses per interface. Link-local ones say nothing about
/// whether the provider gave the router anything; temporary and deprecated
/// ones are left out too.
fn addresses6(sys: &Sys) -> HashMap<String, Vec<String>> {
    parse_addresses(&sys.run("ip", &["-j", "-6", "addr", "show", "scope", "global", "-temporary", "-deprecated"]).stdout)
}

/// The metric of the default route through each interface that has one. Where
/// an interface has several, the lowest: that is the one the kernel uses.
fn default_routes(sys: &Sys) -> HashMap<String, u32> {
    parse_default_routes(&sys.run("ip", &["-j", "-4", "route", "show", "default"]).stdout)
}

fn parse_default_routes(json: &str) -> HashMap<String, u32> {
    let mut map: HashMap<String, u32> = HashMap::new();
    if let Ok(Value::Array(routes)) = serde_json::from_str::<Value>(json) {
        for route in routes {
            let Some(dev) = route["dev"].as_str() else { continue };
            // No metric given means 0, the most preferred there is.
            let metric = route["metric"].as_u64().unwrap_or(0) as u32;
            map.entry(dev.to_string()).and_modify(|m| *m = (*m).min(metric)).or_insert(metric);
        }
    }
    map
}

fn parse_addresses(json: &str) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    if let Ok(Value::Array(links)) = serde_json::from_str::<Value>(json) {
        for link in links {
            let Some(name) = link["ifname"].as_str() else { continue };
            let addrs = link["addr_info"]
                .as_array()
                .map(|a| a.iter().filter_map(|i| Some(format!("{}/{}", i["local"].as_str()?, i["prefixlen"].as_u64()?))).collect())
                .unwrap_or_default();
            map.insert(name.to_string(), addrs);
        }
    }
    map
}

pub fn status(sys: &Sys, cfg: &lignite_core::Resolved, telemetry: &Telemetry) -> Status {
    let demo = telemetry.demo;
    let zones = cfg.zones();
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let load = load_averages(&std::fs::read_to_string("/proc/loadavg").unwrap_or_default());
    let system = SystemInfo {
        hostname: cfg.system.hostname.clone(),
        version: env!("CARGO_PKG_VERSION"),
        uptime_secs: std::fs::read_to_string("/proc/uptime").ok().and_then(|t| t.split('.').next()?.parse().ok()).unwrap_or(0),
        load1: load[0],
        load5: load[1],
        load15: load[2],
        mem_total_kb: proc_value(&meminfo, "MemTotal:"),
        mem_available_kb: proc_value(&meminfo, "MemAvailable:"),
        swap_total_kb: proc_value(&meminfo, "SwapTotal:"),
        swap_free_kb: proc_value(&meminfo, "SwapFree:"),
        cpu_count: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
    };

    let addrs = addresses(sys);
    let defaults = default_routes(sys);
    // The demo's upstream networks are all there, each with the metric it was given.
    let demo_metric = |name: &str| cfg.networks.iter().find(|n| n.name == name && n.default_route()).map(|n| n.route_metric());
    let addrs6 = if cfg.ipv6_active() { addresses6(sys) } else { HashMap::new() };
    // Demo mode shows what a provider's block looks like once handed on.
    let demo6: Vec<&str> = if demo { cfg.ipv6_networks().iter().map(|n| n.name.as_str()).collect() } else { vec![] };
    let interfaces = zones
        .iter()
        .map(|z| {
            let s = telemetry.samples.get(&z.ifname).copied().unwrap_or_default();
            let present = demo || sys.exists(&format!("/sys/class/net/{}", z.ifname));
            let state = sysfs(sys, &z.ifname, "operstate").unwrap_or_default();
            InterfaceStatus {
                zone: z.name.clone(),
                kind: match z.kind {
                    ZoneKind::Wan => "wan",
                    ZoneKind::Lan => "lan",
                    ZoneKind::Vpn => "vpn",
                },
                ifname: z.ifname.clone(),
                present,
                // Tunnels report "unknown"; they are up whenever they exist.
                up: demo || state == "up" || (present && state == "unknown" && z.kind == ZoneKind::Vpn),
                speed_mbps: if demo { Some(10_000) } else { sysfs(sys, &z.ifname, "speed").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0).map(|v| v as u32) },
                mac: sysfs(sys, &z.ifname, "address").filter(|m| m != "00:00:00:00:00:00" && !m.is_empty()),
                addresses: match addrs.get(&z.ifname) {
                    Some(a) => a.clone(),
                    None if demo => z.cidr.map(|c| vec![format!("{}/{}", c.addr, c.prefix)]).unwrap_or_else(|| vec!["203.0.113.24/24".into()]),
                    None => vec![],
                },
                addresses6: match addrs6.get(&z.ifname) {
                    Some(a) => a.clone(),
                    None if demo && cfg.ipv6_active() && z.kind == ZoneKind::Wan => vec!["2001:db8:0:1:1c2f:8dff:fe3a:9b10/64".into()],
                    None => demo6.iter().position(|n| *n == z.name).map(|i| vec![format!("2001:db8:35{i:x}0::1/64")]).unwrap_or_default(),
                },
                rx_bytes: s.rx,
                tx_bytes: s.tx,
                rx_bps: s.rx_bps,
                tx_bps: s.tx_bps,
                default_metric: if demo { demo_metric(&z.name) } else { defaults.get(&z.ifname).copied() },
            }
        })
        .collect();

    // The core's services, then those the switched-on plugins want running.
    let mut wanted: Vec<(String, bool)> = render::services(cfg).into_iter().map(|s| (s.unit.to_string(), s.wanted)).collect();
    wanted.extend(cfg.ext.services.iter().filter(|(_, s)| s.wanted).map(|(_, s)| (s.unit.clone(), true)));
    let mut args = vec!["is-active"];
    args.extend(wanted.iter().map(|(unit, _)| unit.as_str()));
    let out = sys.run("systemctl", &args);
    let states: Vec<&str> = out.stdout.lines().collect();
    let services = wanted
        .iter()
        .enumerate()
        .filter(|(_, (unit, _))| unit != cfg.platform.unit(lignite_core::platform::Unit::Nmb))
        .map(|(i, (unit, wanted))| ServiceStatus { unit: unit.clone(), wanted: *wanted, active: if out.skipped { *wanted } else { states.get(i) == Some(&"active") } })
        .collect();

    let leases = leases(sys, cfg, demo);

    Status { system, interfaces, services, leases, history: telemetry.history.iter().cloned().collect(), apply: apply_status(sys) }
}

/// Current DHCP leases as dnsmasq records them. Demo mode invents a few.
pub fn leases(sys: &Sys, cfg: &Config, demo: bool) -> Vec<Lease> {
    let zones = cfg.zones();
    let zone_of = |address: &str| parse_ipv4(address).and_then(|ip| zones.iter().find(|z| z.kind != ZoneKind::Wan && z.cidr.is_some_and(|c| c.contains(ip)))).map(|z| z.name.clone());
    let mut leases: Vec<Lease> = sys
        .read(LEASES_PATH)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            // expiry mac address hostname client-id
            let f: Vec<&str> = line.split_whitespace().collect();
            (f.len() >= 4 && parse_ipv4(f[2]).is_some()).then(|| Lease {
                mac: f[1].to_string(),
                address: f[2].to_string(),
                hostname: Some(f[3].to_string()).filter(|h| h != "*"),
                expires: f[0].parse().unwrap_or(0),
                zone: zone_of(f[2]),
            })
        })
        .collect();
    if demo && leases.is_empty() {
        let names = ["laptop", "phone", "tv", "printer", "thermostat", "camera", "tablet"];
        for (i, z) in zones.iter().filter(|z| z.dhcp).enumerate() {
            let Some(c) = z.cidr else { continue };
            for n in 0..(3 - i.min(2)) {
                let ip = std::net::Ipv4Addr::from(u32::from(c.network()) + 100 + n as u32);
                leases.push(Lease { mac: format!("02:00:5e:{:02x}:00:{:02x}", i, n), address: ip.to_string(), hostname: Some(names[(i * 3 + n) % names.len()].to_string()), expires: now() / 3600 * 3600 + 3600 * (n as u64 + 2), zone: Some(z.name.clone()) });
            }
        }
    }
    leases
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Nic {
    pub name: String,
    pub driver: Option<String>,
    pub mac: Option<String>,
    pub speed_mbps: Option<u32>,
    /// A link is established.
    pub up: bool,
    /// The interface is switched on. A port no network uses stays off, and
    /// then nothing can be said about its cable or module.
    pub enabled: bool,
    /// A Wi-Fi interface: an upstream network (joined to someone else's Wi-Fi) or an access point.
    pub wireless: bool,
}

/// Physical network cards (those backed by a device, so no VLANs or tunnels).
pub fn physical_interfaces(sys: &Sys) -> Vec<Nic> {
    sys.list("/sys/class/net")
        .into_iter()
        .filter(|name| sys.exists(&format!("/sys/class/net/{name}/device")))
        .map(|name| {
            let driver = std::fs::read_link(sys.path(&format!("/sys/class/net/{name}/device/driver"))).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            // `flags` is hexadecimal; bit 0 is IFF_UP (administratively up).
            let enabled = sysfs(sys, &name, "flags").and_then(|f| u32::from_str_radix(f.trim_start_matches("0x"), 16).ok()).is_some_and(|f| f & 1 == 1);
            Nic {
                driver,
                mac: sysfs(sys, &name, "address"),
                speed_mbps: sysfs(sys, &name, "speed").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0).map(|v| v as u32),
                up: sysfs(sys, &name, "operstate").as_deref() == Some("up"),
                enabled,
                wireless: crate::wifi::is_wireless(sys, &name),
                name,
            }
        })
        .collect()
}

#[derive(Serialize, Default, Clone, Copy, PartialEq, Debug)]
pub struct Counter {
    pub packets: u64,
    pub bytes: u64,
}

/// Per-rule packet counters parsed from `nft -j list table inet lignite`.
pub fn parse_counters(json: &str) -> HashMap<String, Counter> {
    let mut map = HashMap::new();
    let Ok(v) = serde_json::from_str::<Value>(json) else { return map };
    for item in v["nftables"].as_array().into_iter().flatten() {
        let rule = &item["rule"];
        let Some(id) = rule["comment"].as_str().and_then(|c| c.strip_prefix("rule:")) else { continue };
        let counter = rule["expr"].as_array().into_iter().flatten().find_map(|e| e.get("counter"));
        if let Some(c) = counter {
            map.insert(id.to_string(), Counter { packets: c["packets"].as_u64().unwrap_or(0), bytes: c["bytes"].as_u64().unwrap_or(0) });
        }
    }
    map
}

#[derive(Serialize)]
pub struct Alert {
    pub time: String,
    pub signature: String,
    pub category: String,
    pub severity: u64,
    pub source: String,
    pub destination: String,
    pub protocol: String,
    pub action: String,
    /// The local network the alert concerns, when one can be named: the
    /// network either address belongs to, else the one Suricata captured it
    /// on. `A → B` when the two ends are on different local networks.
    pub network: Option<String>,
    /// The two addresses by themselves, and the port that was connected to,
    /// for whoever wants to act on them: `source` and `destination` are for reading.
    #[serde(rename = "sourceAddress")]
    src_ip: String,
    #[serde(rename = "destinationAddress")]
    dest_ip: String,
    #[serde(rename = "destinationPort", skip_serializing_if = "Option::is_none")]
    dest_port: Option<u64>,
    /// The interface Suricata captured the packet on, and its VLAN tag.
    #[serde(skip)]
    in_iface: String,
    #[serde(skip)]
    vlan: Option<u64>,
}

/// Fills in each alert's `network`. `public6` is each interface's public
/// IPv6 addresses with prefix length, which is how an IPv6 address is told
/// apart: the block a network holds comes from the provider and changes.
pub fn name_networks(alerts: &mut [Alert], cfg: &Config, public6: &HashMap<String, Vec<String>>) {
    use std::net::IpAddr;
    let zones = cfg.zones();
    let local: Vec<&lignite_core::config::Zone> = zones.iter().filter(|z| z.kind != ZoneKind::Wan).collect();
    // (network bits, prefix length) of every block held by a local network.
    let blocks: Vec<(&str, u128, u32)> = local
        .iter()
        .flat_map(|z| public6.get(&z.ifname).into_iter().flatten().map(move |a| (z.name.as_str(), a)))
        .filter_map(|(name, a)| {
            let (addr, len) = a.split_once('/')?;
            let len: u32 = len.parse().ok().filter(|l| (1..=128).contains(l))?;
            let bits = u128::from(addr.parse::<std::net::Ipv6Addr>().ok()?);
            Some((name, bits >> (128 - len), len))
        })
        .collect();
    let home = |ip: &str| -> Option<&str> {
        match ip.parse::<IpAddr>().ok()? {
            IpAddr::V4(v4) => local.iter().find(|z| z.cidr.is_some_and(|c| c.contains(v4))).map(|z| z.name.as_str()),
            IpAddr::V6(v6) => blocks.iter().find(|(_, bits, len)| u128::from(v6) >> (128 - len) == *bits).map(|(name, _, _)| *name),
        }
    };
    for a in alerts {
        // A tagged packet seen on a port belongs to that tag's network, not
        // to the untagged network on the same port.
        let tagged = cfg.networks.iter().find(|n| a.vlan.is_some() && n.interface == a.in_iface && n.vlan.map(u64::from) == a.vlan);
        let captured_on = tagged.or_else(|| cfg.networks.iter().find(|n| n.ifname() == a.in_iface)).map(|n| n.name.as_str());
        a.network = match (home(&a.src_ip), home(&a.dest_ip)) {
            (Some(from), Some(to)) if from != to => Some(format!("{from} → {to}")),
            (Some(one), _) | (None, Some(one)) => Some(one.to_string()),
            (None, None) => captured_on.map(str::to_string),
        };
    }
}

/// The newest alerts from the tail of Suricata's EVE log.
pub fn parse_alerts(text: &str, limit: usize) -> Vec<Alert> {
    let mut out: Vec<Alert> = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["event_type"] == "alert")
        .take(limit)
        .map(|v| {
            let end = |ip: &str, port: &str| match v[port].as_u64() {
                Some(p) => format!("{}:{p}", v[ip].as_str().unwrap_or("?")),
                None => v[ip].as_str().unwrap_or("?").to_string(),
            };
            let text = |value: &Value| value.as_str().unwrap_or("").to_string();
            Alert {
                time: text(&v["timestamp"]),
                signature: text(&v["alert"]["signature"]),
                category: text(&v["alert"]["category"]),
                severity: v["alert"]["severity"].as_u64().unwrap_or(0),
                source: end("src_ip", "src_port"),
                destination: end("dest_ip", "dest_port"),
                protocol: text(&v["proto"]),
                action: text(&v["alert"]["action"]),
                network: None,
                src_ip: text(&v["src_ip"]),
                dest_ip: text(&v["dest_ip"]),
                dest_port: v["dest_port"].as_u64().filter(|p| (1..=65535).contains(p)),
                in_iface: text(&v["in_iface"]),
                vlan: v["vlan"].as_array().and_then(|tags| tags.first()).and_then(Value::as_u64),
            }
        })
        .collect();
    out.reverse();
    out
}

pub fn alerts(sys: &Sys, cfg: Option<&Config>, limit: usize) -> Vec<Alert> {
    let mut alerts = read_alerts(sys, limit);
    if let Some(cfg) = cfg {
        name_networks(&mut alerts, cfg, &addresses6(sys));
    }
    alerts
}

/// Seconds since 1970 as `2026-12-25T18:23:22+0000`, the shape Suricata writes.
pub fn utc_timestamp(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days to a calendar date (Howard Hinnant's civil-from-days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+0000", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// A few invented alerts, so the demo's table has something in it.
pub fn demo_alerts(cfg: &Config) -> Vec<Alert> {
    let line = |ago: u64, sig: &str, category: &str, severity: u8, src: &str, dst: &str, iface: &str| {
        let t = utc_timestamp(now().saturating_sub(ago));
        format!(r#"{{"timestamp":"{t}","event_type":"alert","src_ip":"{src}","src_port":51844,"dest_ip":"{dst}","dest_port":443,"proto":"TCP","in_iface":"{iface}","alert":{{"signature":"{sig}","category":"{category}","severity":{severity},"action":"allowed"}}}}"#)
    };
    let log = [
        line(40, "SURICATA STREAM Packet with invalid ack", "Generic Protocol Command Decode", 3, "2001:db8:24:1:59bf:fee:fa8b:80f6", "2607:6bc0::10", "enp1s0f1"),
        line(900, "ET INFO Observed DNS over HTTPS domain", "Potentially Bad Traffic", 2, "192.168.20.104", "104.16.248.249", "enp1s0f0"),
        line(4200, "ET SCAN Suspicious inbound to mySQL port 3306", "Attempted Information Leak", 2, "192.168.30.101", "192.168.10.20", "enp1s0f1.30"),
        line(9000, "ET DROP Dshield Block Listed Source group 1", "Misc Attack", 2, "198.51.100.77", "203.0.113.24", "enp1s0f0"),
    ]
    .join("\n");
    let mut alerts = parse_alerts(&log, 50);
    let blocks: HashMap<String, Vec<String>> = [("enp1s0f1".to_string(), vec!["2001:db8:24:1::1/64".to_string()])].into();
    name_networks(&mut alerts, cfg, &blocks);
    alerts
}

fn read_alerts(sys: &Sys, limit: usize) -> Vec<Alert> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(sys.path(EVE_PATH)) else { return vec![] };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let window = 2 << 20;
    if file.seek(SeekFrom::Start(len.saturating_sub(window))).is_err() {
        return vec![];
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return vec![];
    }
    parse_alerts(&String::from_utf8_lossy(&bytes), limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_route_through_each_interface() {
        // As `ip -j -4 route show default` prints it: a tethered phone, Wi-Fi, and a route with no metric.
        let json = r#"[{"dst":"default","gateway":"10.81.0.1","dev":"enp0s20f0u8","protocol":"dhcp","prefsrc":"10.81.0.7","metric":100,"flags":[]},
                       {"dst":"default","gateway":"192.168.11.1","dev":"wlan0","protocol":"dhcp","prefsrc":"192.168.11.198","metric":600,"flags":[]},
                       {"dst":"default","gateway":"192.168.11.1","dev":"wlan0","protocol":"static","metric":2048,"flags":[]},
                       {"dst":"default","gateway":"203.0.113.1","dev":"eno1","flags":[]}]"#;
        let routes = parse_default_routes(json);
        assert_eq!(routes.len(), 3);
        assert_eq!(routes["enp0s20f0u8"], 100);
        assert_eq!(routes["wlan0"], 600, "of two through one interface, the one the kernel uses");
        assert_eq!(routes["eno1"], 0, "no metric is the most preferred there is");
        assert!(parse_default_routes("").is_empty() && parse_default_routes("[]").is_empty());
    }

    #[test]
    fn the_last_hour_is_kept_as_half_minutes() {
        let reading = |rx: f64, load1: f64, mem: u64| Reading { rx_bps: rx, tx_bps: rx / 4.0, load1, mem_used_kb: mem, swap_used_kb: 10 };
        let mut hour = Hour::default();
        // Readings within one half minute make no point yet.
        assert!(!hour.record(3000, reading(100.0, 1.0, 1000)));
        assert!(!hour.record(3002, reading(300.0, 2.0, 3000)));
        assert!(hour.points.is_empty());
        // The first reading of the next half minute completes the one before: its average, and its peak.
        assert!(hour.record(3030, reading(50.0, 0.5, 500)));
        assert_eq!(hour.points.len(), 1);
        assert_eq!(hour.points[0], HourPoint { time: 3000, rx_bps: 200.0, tx_bps: 50.0, rx_peak_bps: 300.0, tx_peak_bps: 75.0, load1: 1.5, mem_used_kb: 2000, swap_used_kb: 10 });
        assert!(!hour.record(3040, reading(50.0, 0.5, 500)));
        // An hour holds 120 of them; older ones go.
        for i in 0..200 {
            hour.record(3060 + i * 30, reading(i as f64, 0.1, 1));
        }
        assert_eq!(hour.points.len(), HOUR_POINTS);
        assert_eq!(hour.points.back().unwrap().time, 3060 + 198 * 30);
        assert!(hour.points.iter().zip(hour.points.iter().skip(1)).all(|(a, b)| b.time == a.time + HOUR_STEP_SECS));
        let json = serde_json::to_value(&hour.points[0]).unwrap();
        // After a gap in which nothing was read, what is older than the hour is gone, not shown as recent.
        let last = 3060 + 199 * 30;
        hour.record(last + 600, reading(1.0, 0.1, 1));
        assert_eq!(hour.points.len(), HOUR_POINTS - 20 + 1, "ten minutes on, ten minutes' worth has gone");
        assert!(hour.record(last + 600 + 4000, reading(1.0, 0.1, 1)));
        assert!(hour.points.is_empty(), "more than an hour on, nothing of it is left");
        assert!(json.get("rxPeakBps").is_some() && json.get("memUsedKb").is_some());
    }

    #[test]
    fn writes_times_the_way_suricata_does() {
        assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00+0000");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00+0000");
        assert_eq!(utc_timestamp(1_798_223_002), "2026-12-25T18:23:22+0000");
        let demo = demo_alerts(&Config::demo());
        assert_eq!(demo.iter().map(|a| a.network.as_deref()).collect::<Vec<_>>(), [Some("LAN"), Some("Guest"), Some("IoT → LAN"), Some("WAN")]);
    }

    #[test]
    fn names_the_network_an_alert_concerns() {
        let eve = |src: &str, dst: &str, iface: &str, vlan: &str| format!(r#"{{"timestamp":"t","event_type":"alert","src_ip":"{src}","src_port":1,"dest_ip":"{dst}","dest_port":443,"proto":"TCP","in_iface":"{iface}"{vlan},"alert":{{"signature":"s","category":"c","severity":3,"action":"allowed"}}}}"#);
        let log = [
            eve("2600:1700:291:353f:59bf:fee:fa8b:80f6", "2607:6bc0::10", "enp1s0f1", ""), // a LAN device by its IPv6 block
            eve("192.168.20.55", "93.184.216.34", "enp1s0f0", ""),                        // a Guest device by IPv4, though captured upstream
            eve("192.168.10.20", "192.168.30.7", "enp1s0f1", ""),                         // between two local networks
            eve("198.51.100.9", "203.0.113.24", "enp1s0f0", ""),                          // neither end local: where it was captured
            eve("fe80::1", "ff02::1", "enp1s0f1", r#","vlan":[30]"#),                     // link-local on a tagged network
            eve("198.51.100.9", "203.0.113.24", "", ""),                                  // inline mode records no interface
            eve("2600:1700:291:3540::1", "2607:6bc0::10", "", ""),                        // an IPv6 address in nobody's block
        ]
        .join("\n");
        let mut alerts = parse_alerts(&log, 50);
        assert_eq!(alerts.len(), 7);
        let cfg = Config::demo();
        let blocks: HashMap<String, Vec<String>> = [("enp1s0f1".to_string(), vec!["2600:1700:291:353f::1/64".to_string()]), ("enp1s0f0".to_string(), vec!["2600:1700:291:3530::49/128".to_string()])].into();
        name_networks(&mut alerts, &cfg, &blocks);
        let named: Vec<Option<&str>> = alerts.iter().map(|a| a.network.as_deref()).collect();
        assert_eq!(named, [Some("LAN"), Some("Guest"), Some("LAN → IoT"), Some("WAN"), Some("IoT"), None, None]);
        // The console receives the name, and the addresses and port by themselves; not where Suricata heard it.
        let json = serde_json::to_value(&alerts[0]).unwrap();
        assert_eq!(json["network"], "LAN");
        assert!(json.get("in_iface").is_none() && json.get("src_ip").is_none());
        assert_eq!(json["destinationPort"], 443);
        assert!(json["sourceAddress"].is_string() && json["destinationAddress"].is_string());
        assert_eq!(format!("{}:1", json["sourceAddress"].as_str().unwrap()), json["source"]);
    }

    #[test]
    fn reads_all_three_load_averages() {
        assert_eq!(load_averages("0.52 1.25 2.00 3/811 40212\n"), [0.52, 1.25, 2.0]);
        assert_eq!(load_averages(""), [0.0, 0.0, 0.0]);
        assert_eq!(load_averages("0.4 nonsense"), [0.4, 0.0, 0.0]);
    }

    #[test]
    fn lists_every_physical_port_including_unused_ones() {
        let dir = std::env::temp_dir().join(format!("lignite-nics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sys = Sys::new(Some(dir.clone()), false);
        // name, has a device behind it, flags, operstate, speed
        for (name, physical, flags, state, speed) in [
            ("eno1", true, "0x1003", "up", "1000"),
            ("enp1s0f0np0", true, "0x1002", "down", "-1"),
            ("enp1s0f1np1", true, "0x1003", "down", "-1"),
            ("lo", false, "0x9", "unknown", ""),
            ("eno1.20", false, "0x1003", "up", "1000"),
            ("wg0", false, "0x91", "unknown", ""),
        ] {
            let base = format!("/sys/class/net/{name}");
            sys.write(&format!("{base}/flags"), &format!("{flags}\n"), 0o644).unwrap();
            sys.write(&format!("{base}/operstate"), &format!("{state}\n"), 0o644).unwrap();
            sys.write(&format!("{base}/address"), "68:05:ca:7d:5e:ca\n", 0o644).unwrap();
            sys.write(&format!("{base}/speed"), &format!("{speed}\n"), 0o644).unwrap();
            if physical {
                sys.mkdir(&format!("{base}/device"), 0o755).unwrap();
            }
        }
        let nics = physical_interfaces(&sys);
        let names: Vec<&str> = nics.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["eno1", "enp1s0f0np0", "enp1s0f1np1"], "VLANs, tunnels and loopback are not hardware");
        let state = |name: &str| nics.iter().find(|n| n.name == name).map(|n| (n.enabled, n.up, n.speed_mbps)).unwrap();
        assert_eq!(state("eno1"), (true, true, Some(1000)));
        assert_eq!(state("enp1s0f0np0"), (false, false, None), "a port no network uses is switched off");
        assert_eq!(state("enp1s0f1np1"), (true, false, None), "switched on, but no cable or module");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn counters_from_nft_json() {
        let json = r#"{"nftables":[{"metainfo":{"version":"1.1.3"}},{"table":{"family":"inet","name":"lignite"}},
          {"rule":{"family":"inet","table":"lignite","chain":"prerouting","comment":"rule:fw","expr":[{"dnat":{"addr":"192.168.10.20"}}]}},
          {"rule":{"family":"inet","table":"lignite","chain":"forward","comment":"rule:01","expr":[{"match":{}},{"counter":{"packets":42,"bytes":4200}},{"accept":null}]}},
          {"rule":{"family":"inet","table":"lignite","chain":"input","comment":"LAN services","expr":[{"accept":null}]}}]}"#;
        let c = parse_counters(json);
        assert_eq!(c.len(), 1);
        assert_eq!(c["01"], Counter { packets: 42, bytes: 4200 });
        assert!(parse_counters("not json").is_empty());
    }

    #[test]
    fn alerts_from_eve_log() {
        let log = concat!(
            r#"{"timestamp":"2026-12-13T10:00:00.000000+0000","event_type":"flow","src_ip":"1.1.1.1"}"#, "\n",
            r#"{"timestamp":"2026-12-13T10:00:01.000000+0000","event_type":"alert","src_ip":"192.168.30.7","src_port":51000,"dest_ip":"203.0.113.9","dest_port":443,"proto":"TCP","alert":{"action":"allowed","signature":"ET MALWARE Example","category":"A Network Trojan was detected","severity":1}}"#, "\n",
            "truncated {\n",
            r#"{"timestamp":"2026-12-13T10:00:02.000000+0000","event_type":"alert","src_ip":"192.168.30.8","dest_ip":"203.0.113.9","proto":"ICMP","alert":{"action":"blocked","signature":"Second","category":"Misc","severity":3}}"#, "\n",
        );
        let a = parse_alerts(log, 10);
        assert_eq!(a.len(), 2);
        assert_eq!((a[0].source.as_str(), a[0].destination.as_str(), a[0].severity), ("192.168.30.7:51000", "203.0.113.9:443", 1));
        assert_eq!((a[1].source.as_str(), a[1].action.as_str()), ("192.168.30.8", "blocked"));
        assert_eq!(parse_alerts(log, 1)[0].signature, "Second");
    }
}
