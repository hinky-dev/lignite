//! Wi-Fi on the router's own radios.
//!
//! A wireless interface can be one of two things. As an **upstream
//! network** it is a link to someone else's Wi-Fi network: Lignite gives it
//! its address and its place among the upstream networks, and joining that
//! network (its name and passphrase) stays with the program the system
//! already uses for that, iwd or wpa_supplicant. As a **local network** it
//! is an access point: a Wi-Fi network of the router's own, run by hostapd
//! with the settings `lignite_core::wifi` generates.
//!
//! An access point's passphrase is kept apart from the configuration, in a
//! root-only file under `/etc/lignite/secrets/wifi`, in the form hostapd
//! reads. It is never returned by the API, shown in previews, or included in
//! configuration exports. This module is the only code that writes it, and
//! nothing in Lignite reads it back.
//!
//! What can be told from the system about either arrangement is said here,
//! as issues beside the ones the configuration check finds by itself.

use crate::sys::Sys;
use anyhow::{bail, Result};
use lignite_core::config::{AccessPoint, Config, Network, NetworkKind, WifiBand, WifiSecurity};
use lignite_core::net::valid_id;
use lignite_core::validate::{Issue, Severity};
use lignite_core::wifi::{access_points, frequency, secret_path, unit, valid_passphrase, SECRETS_DIR};
use serde::Serialize;

/// A stored passphrase that no access point in the configuration names is
/// removed once it is this old. Not sooner: it may belong to an access point
/// that is in the console's draft and has not been applied yet.
const ORPHAN_SECS: u64 = 86_400;
/// hostapd takes the passphrase of everyone who joins from a line that
/// begins with this address, which stands for "any device".
const ANY_DEVICE: &str = "00:00:00:00:00:00";

/// Whether an interface is a wireless one, as the kernel presents it.
pub fn is_wireless(sys: &Sys, ifname: &str) -> bool {
    ["wireless", "phy80211"].iter().any(|mark| sys.exists(&format!("/sys/class/net/{ifname}/{mark}")))
}

// ---- the passphrase ---------------------------------------------------------

/// Stores the passphrase of an access point, in the form hostapd reads.
pub fn set_passphrase(sys: &Sys, id: &str, passphrase: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("not a valid access point id");
    }
    if !valid_passphrase(passphrase) {
        bail!("a Wi-Fi passphrase is 8 to 63 characters: letters, digits, punctuation and spaces, without accents or emoji, and with no space at either end");
    }
    sys.mkdir("/etc/lignite/secrets", 0o700)?;
    sys.mkdir(SECRETS_DIR, 0o700)?;
    sys.write(&secret_path(id), &format!("{ANY_DEVICE} {passphrase}\n"), 0o600)?;
    Ok(())
}

pub fn remove_passphrase(sys: &Sys, id: &str) -> Result<bool> {
    if !valid_id(id) {
        bail!("not a valid access point id");
    }
    Ok(sys.remove(&secret_path(id))?)
}

/// Whether a passphrase is stored under an id. Only that it is there, and
/// looks like one, is looked at.
pub fn has_passphrase(sys: &Sys, id: &str) -> bool {
    valid_id(id) && sys.read(&secret_path(id)).is_some_and(|text| text.trim_end_matches('\n').strip_prefix(ANY_DEVICE).and_then(|rest| rest.strip_prefix(' ')).is_some_and(valid_passphrase))
}

/// The ids that have a passphrase stored.
pub fn stored(sys: &Sys) -> Vec<String> {
    sys.list(SECRETS_DIR).into_iter().filter_map(|name| name.strip_suffix(".psk").map(str::to_string)).filter(|id| has_passphrase(sys, id)).collect()
}

/// Removes stored passphrases that belong to no access point any more.
pub fn forget_orphans(sys: &Sys, cfg: &Config) -> Vec<String> {
    let mut removed = vec![];
    for name in sys.list(SECRETS_DIR) {
        let Some(id) = name.strip_suffix(".psk") else { continue };
        if access_points(cfg).any(|(_, ap)| ap.id == id) {
            continue;
        }
        let path = format!("{SECRETS_DIR}/{name}");
        let age = std::fs::metadata(sys.path(&path)).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs());
        if age.is_some_and(|a| a >= ORPHAN_SECS) && sys.remove(&path).unwrap_or(false) {
            removed.push(id.to_string());
        }
    }
    removed
}

/// Whether an access point has what it needs to start: a passphrase, unless it is an open one.
pub fn ready(sys: &Sys, ap: &AccessPoint) -> bool {
    ap.security == WifiSecurity::Open || has_passphrase(sys, &ap.id)
}

// ---- the radio --------------------------------------------------------------

/// What a radio can do, as `iw phy <name> info` describes it.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Radio {
    /// The kinds of interface its driver offers, as iw names them: `managed`, `AP`, ...
    pub modes: Vec<String>,
    /// Centre frequencies, in MHz, of the channels it has and may use under the rules in force now.
    pub usable: Vec<u32>,
    /// Those it has but the rules in force now switch off.
    pub disabled: Vec<u32>,
}

impl Radio {
    pub fn access_point(&self) -> bool {
        self.modes.iter().any(|m| m == "AP")
    }

    /// Whether it has any channel of a band.
    pub fn has_band(&self, band: WifiBand) -> bool {
        let range = match band {
            WifiBand::Band24 => 2400..2500,
            WifiBand::Band5 => 5150..5900,
        };
        self.usable.iter().chain(&self.disabled).any(|f| range.contains(f))
    }
}

/// Reads `iw phy <name> info`: the list under "Supported interface modes",
/// and every frequency line (`* 5180.0 MHz [36] (20.0 dBm)`, or
/// `(disabled)` in place of the power).
pub fn parse_radio(text: &str) -> Radio {
    let mut radio = Radio::default();
    let mut in_modes = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Supported interface modes") {
            in_modes = true;
            continue;
        }
        if in_modes {
            match trimmed.strip_prefix("* ") {
                Some(mode) => {
                    radio.modes.push(mode.to_string());
                    continue;
                }
                None => in_modes = false,
            }
        }
        let Some(rest) = trimmed.strip_prefix("* ") else { continue };
        let Some((number, after)) = rest.split_once(" MHz") else { continue };
        let Some(mhz) = number.parse::<f64>().ok().filter(|f| (1000.0..100_000.0).contains(f)) else { continue };
        if !after.trim_start().starts_with('[') {
            continue;
        }
        if after.contains("(disabled)") { radio.disabled.push(mhz as u32) } else { radio.usable.push(mhz as u32) }
    }
    radio
}

/// The radio behind an interface, when the system can be asked.
pub fn radio(sys: &Sys, ifname: &str) -> Option<Radio> {
    let phy = sys.read(&format!("/sys/class/net/{ifname}/phy80211/name"))?;
    let out = sys.run("iw", &["phy", phy.trim(), "info"]);
    (out.ok && !out.skipped).then(|| parse_radio(&out.stdout)).filter(|r| !r.modes.is_empty())
}

/// The country whose radio rules are in force, from `iw reg get`: the
/// first `country XX:` line. `None` for the rules of nowhere in particular.
pub fn parse_country(text: &str) -> Option<String> {
    let code = text.lines().find_map(|l| l.trim().strip_prefix("country "))?.split(':').next()?.trim().to_string();
    lignite_core::wifi::valid_country(&code).then_some(code)
}

/// How many devices are joined to an access point, from `iw dev <if> station dump`.
pub fn parse_stations(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("Station ")).count()
}

// ---- what the console is shown -----------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioStatus {
    pub interface: String,
    /// Whether its driver can run an access point; `None` when that could not be asked.
    pub access_point: Option<bool>,
    /// Whether it has channels on each band; both `true` when that could not be asked.
    pub band24: bool,
    pub band5: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApStatus {
    pub network: String,
    pub interface: String,
    pub id: String,
    pub ssid: String,
    /// `running`, `starting`, `stopped`, `failed`, `no-passphrase` (nothing
    /// stored for it, so it is not started) or `no-interface` (its radio is
    /// not plugged in).
    pub state: String,
    /// Devices joined to it now, while it is running.
    pub stations: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Whether hostapd is installed. It is installed when an access point is first applied.
    pub installed: bool,
    /// The wireless interfaces of this machine.
    pub radios: Vec<RadioStatus>,
    /// The access points of the configuration that is stored.
    pub access_points: Vec<ApStatus>,
    /// The ids that have a passphrase stored, including those of access
    /// points that are only in the console's draft.
    pub stored: Vec<String>,
    /// The country whose radio rules are in force now, if any is set.
    pub country: Option<String>,
}

fn unit_state(sys: &Sys, unit: &str) -> &'static str {
    match sys.run("systemctl", &["is-active", unit]).stdout.trim() {
        "active" | "reloading" => "running",
        "activating" => "starting",
        "failed" => "failed",
        _ => "stopped",
    }
}

pub fn status(sys: &Sys, cfg: &Config, demo: bool) -> Status {
    if demo {
        return Status {
            installed: true,
            radios: vec![RadioStatus { interface: "wlan0".into(), access_point: Some(true), band24: true, band5: true }],
            access_points: access_points(cfg).map(|(n, ap)| ApStatus { network: n.name.clone(), interface: n.interface.clone(), id: ap.id.clone(), ssid: ap.ssid.clone(), state: "running".into(), stations: Some(3) }).collect(),
            stored: access_points(cfg).map(|(_, ap)| ap.id.clone()).collect(),
            country: Some("US".into()),
        };
    }
    let radios = sys
        .list("/sys/class/net")
        .into_iter()
        .filter(|name| is_wireless(sys, name))
        .map(|name| {
            let radio = radio(sys, &name);
            RadioStatus { access_point: radio.as_ref().map(Radio::access_point), band24: radio.as_ref().is_none_or(|r| r.has_band(WifiBand::Band24)), band5: radio.as_ref().is_none_or(|r| r.has_band(WifiBand::Band5)), interface: name }
        })
        .collect();
    let access_points = access_points(cfg)
        .map(|(n, ap)| {
            let state = if !sys.exists(&format!("/sys/class/net/{}", n.interface)) {
                "no-interface"
            } else if !ready(sys, ap) {
                "no-passphrase"
            } else {
                unit_state(sys, &unit(&n.interface))
            };
            let stations = (state == "running").then(|| sys.run("iw", &["dev", &n.interface, "station", "dump"])).filter(|out| out.ok && !out.skipped).map(|out| parse_stations(&out.stdout));
            ApStatus { network: n.name.clone(), interface: n.interface.clone(), id: ap.id.clone(), ssid: ap.ssid.clone(), state: state.into(), stations }
        })
        .collect();
    let reg = sys.run("iw", &["reg", "get"]);
    Status { installed: sys.has(lignite_core::wifi::PROGRAM), radios, access_points, stored: stored(sys), country: (reg.ok && !reg.skipped).then(|| parse_country(&reg.stdout)).flatten() }
}

/// Restarts the access point that a passphrase belongs to, if the router is
/// running it: hostapd reads the passphrase when it starts. Returns whether
/// one was restarted.
pub fn restart_for(sys: &Sys, cfg: &Config, id: &str) -> bool {
    let Some((n, ap)) = access_points(cfg).find(|(_, ap)| ap.id == id) else { return false };
    if !sys.exec || !sys.exists(&format!("/sys/class/net/{}", n.interface)) {
        return false;
    }
    let unit = unit(&n.interface);
    if ready(sys, ap) {
        let _ = sys.run("systemctl", &["enable", "--quiet", &unit]);
        sys.run("systemctl", &["restart", &unit]).ok
    } else {
        // Its passphrase was taken away: it may not go on with the old one.
        let _ = sys.run("systemctl", &["stop", &unit]);
        false
    }
}

// ---- what the system says ----------------------------------------------------

/// Whether iwd is set to give interfaces their addresses itself.
fn iwd_configures_addresses(sys: &Sys) -> bool {
    sys.read("/etc/iwd/main.conf").is_some_and(|text| {
        text.lines().map(str::trim).filter(|l| !l.starts_with('#')).any(|l| {
            let mut parts = l.splitn(2, '=');
            matches!((parts.next().map(str::trim), parts.next().map(str::trim)), (Some(k), Some(v)) if k.eq_ignore_ascii_case("EnableNetworkConfiguration") && v.eq_ignore_ascii_case("true"))
        })
    })
}

fn active(sys: &Sys, unit: &str) -> bool {
    sys.run("systemctl", &["is-active", "--quiet", unit]).ok
}

/// What the system says about an access point: whether its interface is a
/// radio, whether the radio can do it, and what else is holding the radio.
fn access_point_issues(sys: &Sys, i: usize, n: &Network, ap: &AccessPoint, out: &mut Vec<Issue>) {
    let ifname = &n.interface;
    let path = format!("networks[{i}].interface");
    let mut say = |severity: Severity, path: &str, message: String| out.push(Issue { severity, path: path.to_string(), message });
    if !sys.exists(&format!("/sys/class/net/{ifname}")) {
        // Nothing can be told of a machine that is not there to look at (a check away from the router).
        if sys.exec {
            say(Severity::Warning, &path, format!("{ifname} is not there right now. The access point {} starts by itself when it is plugged in.", ap.ssid));
        }
        return;
    }
    if !is_wireless(sys, ifname) {
        say(Severity::Error, &path, format!("{ifname} is not a Wi-Fi interface, so it cannot be an access point. Take the access point off {}, or choose a Wi-Fi interface for it.", n.name));
        return;
    }
    if !sys.exec {
        return;
    }
    if let Some(radio) = radio(sys, ifname) {
        if !radio.access_point() {
            say(Severity::Error, &path, format!("The driver of {ifname} cannot run an access point. What it offers: {}.", radio.modes.join(", ")));
            return;
        }
        let wanted = frequency(ap.band, ap.channel);
        let band = if ap.band == WifiBand::Band5 { "5 GHz" } else { "2.4 GHz" };
        let channel = format!("networks[{i}].accessPoint.channel");
        if !radio.has_band(ap.band) {
            say(Severity::Error, &format!("networks[{i}].accessPoint.band"), format!("The radio of {ifname} has no {band} band. Choose the other band for {}.", ap.ssid));
        } else if radio.disabled.contains(&wanted) {
            say(Severity::Warning, &channel, format!("Channel {} is switched off on {ifname} under the radio rules in force now. If it stays so under those of {}, the access point will not start: choose another channel then.", ap.channel, ap.country));
        } else if !radio.usable.contains(&wanted) {
            say(Severity::Error, &channel, format!("The radio of {ifname} has no channel {} on {band}.", ap.channel));
        }
    }
    if ap.security == WifiSecurity::Wpa2 && !has_passphrase(sys, &ap.id) {
        say(Severity::Warning, &format!("networks[{i}].accessPoint"), format!("No passphrase is stored for {}. The access point is not started until one is: enter it on the Networks page, or with `lignite wifi passphrase {}`.", ap.ssid, n.name));
    }
    if active(sys, "iwd.service") {
        say(Severity::Warning, &path, format!("iwd is running, and it takes every Wi-Fi interface for itself unless it is told not to. Keep it off {ifname} (start it with `--nointerfaces {ifname}`), or the access point and iwd will fight over the radio."));
    }
    if active(sys, &format!("wpa_supplicant@{ifname}.service")) {
        say(Severity::Warning, &path, format!("wpa_supplicant@{ifname} is joining a Wi-Fi network on {ifname}. A radio cannot do that and be an access point at once here: stop and disable that service first."));
    }
}

/// What the system says about the networks that are on wireless interfaces.
pub fn issues(sys: &Sys, cfg: &Config) -> Vec<Issue> {
    let mut out = vec![];
    for (i, n) in cfg.networks.iter().enumerate() {
        if let (NetworkKind::Lan, Some(ap)) = (n.kind, &n.access_point) {
            access_point_issues(sys, i, n, ap, &mut out);
            continue;
        }
        if !is_wireless(sys, &n.interface) {
            continue;
        }
        let path = format!("networks[{i}].interface");
        let ifname = &n.interface;
        if n.kind == NetworkKind::Lan {
            out.push(Issue {
                severity: Severity::Error,
                path,
                message: format!("{ifname} is a Wi-Fi interface. A local network on it has to be a Wi-Fi access point: give {} a Wi-Fi name and a channel. To join someone else's Wi-Fi network with it instead, make it an upstream network.", n.name),
            });
            continue;
        }
        let mut warn = |message: String| out.push(Issue { severity: Severity::Warning, path: path.clone(), message });
        if !sys.exec {
            continue;
        }
        let iwd = active(sys, "iwd.service");
        let supplicant = active(sys, "wpa_supplicant.service") || active(sys, &format!("wpa_supplicant@{ifname}.service"));
        if active(sys, "NetworkManager.service") {
            warn(format!("NetworkManager is running, and Lignite switches it off when it applies. If it is what joins the Wi-Fi network on {ifname}, the link goes with it: set up iwd or wpa_supplicant for {ifname} first."));
        } else if !iwd && !supplicant {
            warn(format!("Nothing on this machine is joining a Wi-Fi network on {ifname}: neither iwd nor wpa_supplicant is running. Lignite gives the interface its address but does not join the network."));
        }
        if iwd && iwd_configures_addresses(sys) {
            warn(format!("iwd is set to give {ifname} its address itself (EnableNetworkConfiguration in /etc/iwd/main.conf), and Lignite does that too. Switch it off there, so that only one of them asks for an address."));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> Sys {
        let dir = std::env::temp_dir().join(format!("lignite-wifi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sys/class/net/wlan0/wireless")).unwrap();
        std::fs::create_dir_all(dir.join("sys/class/net/eth0")).unwrap();
        Sys { root: dir, exec: false }
    }

    fn ap() -> AccessPoint {
        AccessPoint { id: "ap1".into(), ssid: "Home".into(), band: WifiBand::Band24, channel: 6, width: 20, country: "US".into(), security: WifiSecurity::Wpa2, hidden: false, isolate: false }
    }

    #[test]
    fn a_wireless_interface_is_an_upstream_network_or_an_access_point() {
        let sys = scratch("kind");
        assert!(is_wireless(&sys, "wlan0") && !is_wireless(&sys, "eth0") && !is_wireless(&sys, "nosuch0"));

        let mut cfg = Config::starter("wlan0", "eth0", "192.168.10.1/24");
        assert!(issues(&sys, &cfg).is_empty(), "upstream over Wi-Fi is fine");
        // A local network on a radio, with nothing said of a Wi-Fi network: that cannot be meant.
        cfg.networks[1].interface = "wlan0".into();
        cfg.networks[0].interface = "eth0".into();
        let found = issues(&sys, &cfg);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].severity, found[0].path.as_str()), (Severity::Error, "networks[1].interface"));
        assert!(found[0].message.contains("has to be a Wi-Fi access point"), "{}", found[0].message);
        // As an access point it is fine.
        cfg.networks[1].access_point = Some(ap());
        assert!(issues(&sys, &cfg).is_empty(), "{:?}", issues(&sys, &cfg));
        // An access point on a cabled port is not.
        cfg.networks[1].interface = "eth0".into();
        cfg.networks[0].interface = "wlan0".into();
        let found = issues(&sys, &cfg);
        assert_eq!(found.len(), 1);
        assert!(found[0].severity == Severity::Error && found[0].message.contains("eth0 is not a Wi-Fi interface"), "{found:?}");
        // One on a port that is not there cannot be judged from away from the router.
        cfg.networks[1].interface = "wlan7".into();
        assert!(issues(&sys, &cfg).is_empty());
        let _ = std::fs::remove_dir_all(&sys.root);
    }

    #[test]
    fn the_passphrase_is_kept_in_a_file_only_root_reads() {
        use std::os::unix::fs::PermissionsExt;
        let sys = scratch("secret");
        assert!(!has_passphrase(&sys, "ap1") && stored(&sys).is_empty() && !ready(&sys, &ap()));
        assert!(ready(&sys, &AccessPoint { security: WifiSecurity::Open, ..ap() }), "an open one needs none");

        set_passphrase(&sys, "ap1", "correct horse battery").unwrap();
        let path = sys.path("/etc/lignite/secrets/wifi/ap1.psk");
        // In the form hostapd reads: the address that stands for any device, then the passphrase.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "00:00:00:00:00:00 correct horse battery\n");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(has_passphrase(&sys, "ap1") && ready(&sys, &ap()));
        assert_eq!(stored(&sys), ["ap1"]);

        // What could not be a passphrase, or could reach another file, is turned away.
        for bad in ["short", "", &"x".repeat(64), " leading space", "two\nlines here"] {
            assert!(set_passphrase(&sys, "ap1", bad).is_err(), "{bad:?}");
        }
        assert!(set_passphrase(&sys, "../../etc/passwd", "long enough").is_err());
        assert!(has_passphrase(&sys, "ap1"), "a refused one leaves the stored one alone");
        // A file that is there but holds nothing usable does not count.
        std::fs::write(sys.path("/etc/lignite/secrets/wifi/ap2.psk"), "garbage\n").unwrap();
        assert!(!has_passphrase(&sys, "ap2"));
        assert_eq!(stored(&sys), ["ap1"]);

        // One that belongs to an access point of the configuration is kept, however old.
        let mut cfg = Config::starter("eth0", "wlan0", "192.168.10.1/24");
        cfg.networks[1].access_point = Some(ap());
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
        let age = |name: &str| std::fs::File::options().write(true).open(sys.path(&format!("/etc/lignite/secrets/wifi/{name}"))).unwrap().set_modified(old).unwrap();
        age("ap1.psk");
        assert!(forget_orphans(&sys, &cfg).is_empty());
        // One that belongs to none goes once it is a day old, not before: it may be for a draft.
        set_passphrase(&sys, "draft", "not applied yet").unwrap();
        assert!(forget_orphans(&sys, &cfg).is_empty());
        age("draft.psk");
        assert_eq!(forget_orphans(&sys, &cfg), ["draft"]);
        assert!(has_passphrase(&sys, "ap1") && !has_passphrase(&sys, "draft"));

        assert!(remove_passphrase(&sys, "ap1").unwrap() && !remove_passphrase(&sys, "ap1").unwrap());
        assert!(!has_passphrase(&sys, "ap1"));
        let _ = std::fs::remove_dir_all(&sys.root);
    }

    /// What `iw phy phy0 info` printed on a Raspberry Pi 4 (its built-in radio), shortened.
    const PI_4: &str = "Wiphy phy0\n\twiphy index: 0\n\tmax # scan SSIDs: 10\n\tSupported Ciphers:\n\t\t* WEP40 (00-0f-ac:1)\n\t\t* CCMP-128 (00-0f-ac:4)\n\tAvailable Antennas: TX 0 RX 0\n\tSupported interface modes:\n\t\t * IBSS\n\t\t * managed\n\t\t * AP\n\t\t * P2P-client\n\t\t * P2P-GO\n\t\t * P2P-device\n\tBand 1:\n\t\tCapabilities: 0x1022\n\t\t\tHT20/HT40\n\t\tBitrates (non-HT):\n\t\t\t* 1.0 Mbps\n\t\t\t* 54.0 Mbps\n\t\tFrequencies:\n\t\t\t* 2412.0 MHz [1] (20.0 dBm)\n\t\t\t* 2437.0 MHz [6] (20.0 dBm)\n\t\t\t* 2462.0 MHz [11] (20.0 dBm)\n\t\t\t* 2467.0 MHz [12] (disabled)\n\t\t\t* 2472.0 MHz [13] (disabled)\n\t\t\t* 2484.0 MHz [14] (disabled)\n\tBand 2:\n\t\tFrequencies:\n\t\t\t* 5170.0 MHz [34] (20.0 dBm)\n\t\t\t* 5180.0 MHz [36] (20.0 dBm)\n\t\t\t* 5260.0 MHz [52] (20.0 dBm) (radar detection)\n\t\t\t* 5745.0 MHz [149] (20.0 dBm)\n\t\t\t* 5825.0 MHz [165] (20.0 dBm)\n\tvalid interface combinations:\n\t\t * #{ managed } <= 1, #{ AP } <= 1, #{ P2P-client } <= 1, #{ P2P-device } <= 1,\n\t\t   total <= 4, #channels <= 1\n";

    #[test]
    fn reads_what_a_radio_can_do() {
        let pi = parse_radio(PI_4);
        assert_eq!(pi.modes, ["IBSS", "managed", "AP", "P2P-client", "P2P-GO", "P2P-device"]);
        assert!(pi.access_point());
        assert_eq!(pi.usable, [2412, 2437, 2462, 5170, 5180, 5260, 5745, 5825]);
        assert_eq!(pi.disabled, [2467, 2472, 2484]);
        assert!(pi.has_band(WifiBand::Band24) && pi.has_band(WifiBand::Band5));

        // An older iw writes whole numbers; a radio for one band, and one that cannot be an access point.
        let plain = parse_radio("\tSupported interface modes:\n\t\t * managed\n\t\t * monitor\n\tBand 1:\n\t\tFrequencies:\n\t\t\t* 2412 MHz [1] (20.0 dBm)\n\t\t\t* 2417 MHz [2] (no IR)\n");
        assert_eq!((plain.modes.len(), plain.access_point()), (2, false));
        assert_eq!(plain.usable, [2412, 2417]);
        assert!(plain.has_band(WifiBand::Band24) && !plain.has_band(WifiBand::Band5));
        // A band the rules switch off entirely is still a band the radio has.
        assert!(parse_radio("\t\t\t* 5180.0 MHz [36] (disabled)\n").has_band(WifiBand::Band5));
        assert_eq!(parse_radio(""), Radio::default());
        // Nothing else that has "MHz" or a star in it is taken for a channel.
        assert_eq!(parse_radio("\t\t\t* 54.0 Mbps\n\t\tVHT Capabilities:\n\t\t\tSupported Channel Width: neither 160 nor 80+80\n\t\t\t* 80 MHz\n"), Radio::default());

        assert_eq!(parse_country("global\ncountry US: DFS-FCC\n\t(902 - 904 @ 2), (N/A, 30), (N/A)\n").as_deref(), Some("US"));
        assert_eq!(parse_country("global\ncountry 00: DFS-UNSET\n\t(755 - 928 @ 2), (N/A, 20), (N/A), PASSIVE-SCAN\n"), None);
        assert_eq!(parse_country(""), None);

        let dump = "Station 3c:22:fb:01:02:03 (on wlan0)\n\tinactive time:\t1204 ms\n\trx bytes:\t8421\nStation a4:83:e7:0a:0b:0c (on wlan0)\n\tinactive time:\t30 ms\n";
        assert_eq!((parse_stations(dump), parse_stations("")), (2, 0));
    }

    #[test]
    fn the_console_is_told_of_access_points_but_never_their_passphrases() {
        let sys = scratch("status");
        let mut cfg = Config::starter("eth0", "wlan0", "192.168.10.1/24");
        cfg.networks[1].access_point = Some(ap());
        set_passphrase(&sys, "ap1", "correct horse battery").unwrap();
        let status = status(&sys, &cfg, false);
        assert_eq!(status.radios, [RadioStatus { interface: "wlan0".into(), access_point: None, band24: true, band5: true }], "what cannot be asked is not ruled out");
        assert_eq!(status.stored, ["ap1"]);
        assert_eq!(status.access_points.len(), 1);
        assert_eq!((status.access_points[0].network.as_str(), status.access_points[0].interface.as_str(), status.access_points[0].ssid.as_str()), ("LAN", "wlan0", "Home"));
        let text = serde_json::to_string(&status).unwrap();
        assert!(text.contains(r#""accessPoints":[{"network":"LAN","interface":"wlan0","id":"ap1","ssid":"Home""#), "{text}");
        assert!(!text.contains("correct horse"), "{text}");

        // Without its passphrase, and without its radio.
        remove_passphrase(&sys, "ap1").unwrap();
        assert_eq!(super::status(&sys, &cfg, false).access_points[0].state, "no-passphrase");
        cfg.networks[1].interface = "wlan9".into();
        assert_eq!(super::status(&sys, &cfg, false).access_points[0].state, "no-interface");
        // The demo has one radio that can do everything, and every access point running.
        let demo = super::status(&sys, &cfg, true);
        assert_eq!((demo.access_points[0].state.as_str(), demo.radios[0].access_point, demo.stored.as_slice()), ("running", Some(true), ["ap1".to_string()].as_slice()));
        let _ = std::fs::remove_dir_all(&sys.root);
    }

    #[test]
    fn reads_whether_iwd_hands_out_addresses_itself() {
        let sys = scratch("iwd");
        assert!(!iwd_configures_addresses(&sys), "no file, no such setting");
        std::fs::create_dir_all(sys.root.join("etc/iwd")).unwrap();
        for (text, expected) in [
            ("[General]\nEnableNetworkConfiguration=true\n", true),
            ("[General]\n  enablenetworkconfiguration = True\n", true),
            ("[General]\nEnableNetworkConfiguration=false\n", false),
            ("[General]\n#EnableNetworkConfiguration=true\n", false),
            ("[Network]\nNameResolvingService=systemd\n", false),
        ] {
            std::fs::write(sys.root.join("etc/iwd/main.conf"), text).unwrap();
            assert_eq!(iwd_configures_addresses(&sys), expected, "{text:?}");
        }
        let _ = std::fs::remove_dir_all(&sys.root);
    }
}
