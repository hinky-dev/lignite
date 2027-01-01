//! A Wi-Fi link as an upstream network.
//!
//! Lignite gives a wireless interface its address and its place among the
//! upstream networks, as it does for a cabled one. Joining the Wi-Fi network
//! itself (its name and passphrase) stays with the program the system already
//! uses for that, iwd or wpa_supplicant: Lignite does not keep Wi-Fi
//! passphrases and cannot run an access point.
//!
//! What can be told from the system about that arrangement is said here, as
//! issues beside the ones the configuration check finds by itself.

use crate::sys::Sys;
use lignite_core::config::{Config, NetworkKind};
use lignite_core::validate::{Issue, Severity};

/// Whether an interface is a wireless one, as the kernel presents it.
pub fn is_wireless(sys: &Sys, ifname: &str) -> bool {
    ["wireless", "phy80211"].iter().any(|mark| sys.exists(&format!("/sys/class/net/{ifname}/{mark}")))
}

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

/// What the system says about the networks that are on wireless interfaces.
pub fn issues(sys: &Sys, cfg: &Config) -> Vec<Issue> {
    let mut out = vec![];
    for (i, n) in cfg.networks.iter().enumerate() {
        if !is_wireless(sys, &n.interface) {
            continue;
        }
        let path = format!("networks[{i}].interface");
        let ifname = &n.interface;
        if n.kind == NetworkKind::Lan {
            out.push(Issue {
                severity: Severity::Error,
                path,
                message: format!("{ifname} is a Wi-Fi interface. Lignite cannot run an access point yet, so a Wi-Fi interface can only be an upstream network."),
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

    #[test]
    fn a_wireless_interface_is_told_apart_and_may_only_be_upstream() {
        let sys = scratch("kind");
        assert!(is_wireless(&sys, "wlan0") && !is_wireless(&sys, "eth0") && !is_wireless(&sys, "nosuch0"));

        let mut cfg = Config::starter("wlan0", "eth0", "192.168.10.1/24");
        assert!(issues(&sys, &cfg).is_empty(), "upstream over Wi-Fi is fine");
        cfg.networks[1].interface = "wlan0".into();
        cfg.networks[0].interface = "eth0".into();
        let found = issues(&sys, &cfg);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].severity, found[0].path.as_str()), (Severity::Error, "networks[1].interface"));
        assert!(found[0].message.contains("cannot run an access point"));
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
