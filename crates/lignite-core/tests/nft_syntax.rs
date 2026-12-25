//! Feeds generated rulesets to the real `nft` parser inside a throwaway user
//! and network namespace, so no privileges are needed and nothing on the host
//! changes. Skipped when `nft`, `ip` or unprivileged namespaces are missing.

use lignite_core::config::*;
use lignite_core::{nft, Config, Runtime};
use std::process::Command;

fn sandbox_available() -> bool {
    Command::new("unshare")
        .args(["-rn", "sh", "-c", "command -v nft >/dev/null && command -v ip >/dev/null && nft list ruleset"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Loads (not just checks) the ruleset twice, as a reload would.
fn load(ruleset: &str, devices: &[&str]) -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("lignite-nft-{}-{}", std::process::id(), devices.len()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ruleset.nft");
    std::fs::write(&file, ruleset).unwrap();
    let mut script = String::new();
    for d in devices {
        script.push_str(&format!("ip link add {d} type dummy && "));
    }
    script.push_str(&format!("nft -f {0} && nft -f {0} && nft list table inet lignite", file.display()));
    let out = Command::new("unshare").args(["-rn", "sh", "-c", &script]).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("{}\n--- ruleset ---\n{ruleset}", String::from_utf8_lossy(&out.stderr)))
    }
}

fn everything_on() -> Config {
    let mut c = Config::demo();
    c.portal.enabled = true;
    c.portal.networks = vec!["Guest".into()];
    c.dns.intercept = true;
    c.firewall.log_drops = true;
    c.samba.enabled = true;
    c.samba.networks = vec!["LAN".into()];
    c.media.enabled = true;
    c.media.networks = vec!["LAN".into(), "IoT".into()];
    c.media.folders = vec![MediaFolder { path: "/srv/media".into(), kind: MediaKind::All }];
    c.vpn.wireguard = vec![WgTunnel { name: "VPN".into(), interface: "wg0".into(), address: "10.90.0.1/24".into(), listen_port: 51820, management: true, peers: vec![] }];
    c.networks[0].ping = true;
    c.rules[3].port = "5000-5100".into();
    c.rules[4].log = true;
    c.rules.push(Rule {
        id: "fw-web".into(),
        name: "Publish web".into(),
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
        nat: Some(Nat { public_address: "203.0.113.24".into(), public_port: "8444".into() }),
        log: false,
    });
    c.rules.push(Rule {
        id: "fw-game".into(),
        name: "Game".into(),
        source: "WAN".into(),
        destination: "LAN".into(),
        protocol: Protocol::Udp,
        port: "27015".into(),
        action: Action::Allow,
        enabled: true,
        source_host: None,
        destination_host: None,
        source_address: Some("198.51.100.0/24".into()),
        destination_address: Some("192.168.10.30".into()),
        nat: Some(Nat { public_address: ANY.into(), public_port: "27015".into() }),
        log: false,
    });
    c.rules.push(Rule {
        id: "any-icmp".into(),
        name: "Ping anywhere".into(),
        source: ANY.into(),
        destination: ANY.into(),
        protocol: Protocol::Icmp,
        port: ANY.into(),
        action: Action::Block,
        enabled: true,
        source_host: None,
        destination_host: None,
        source_address: None,
        destination_address: None,
        nat: None,
        log: false,
    });
    let issues = lignite_core::validate(&c);
    assert!(!lignite_core::has_errors(&issues), "{issues:?}");
    c
}

#[test]
fn kernel_accepts_generated_rulesets() {
    if !sandbox_available() {
        eprintln!("skipping: nft or unprivileged namespaces unavailable");
        return;
    }
    // Boot-time variants: no device or session knowledge.
    for cfg in [Config::starter("enp1s0f0", "enp1s0f1", "192.168.10.1/24"), Config::demo(), everything_on()] {
        load(&nft::render(&cfg, &Runtime::default()), &[]).unwrap_or_else(|e| panic!("{e}"));
    }

    // Live variant with flowtable and signed-in portal clients.
    let cfg = everything_on();
    let rt = Runtime { flow_devices: vec!["enp1s0f0".into(), "enp1s0f1".into(), "enp1s0f1.30".into()], portal_sessions: vec![("192.168.20.50".parse().unwrap(), 900), ("192.168.20.51".parse().unwrap(), 5)], ..Runtime::default() };
    let listed = load(&nft::render(&cfg, &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("{e}"));
    for needle in ["flowtable ft", "flow add @ft", "192.168.20.50", "dnat ip to 192.168.10.20:443", "masquerade", "redirect to :8480", "rule:fw-game"] {
        assert!(listed.contains(needle), "kernel listing lacks {needle}:\n{listed}");
    }

    // Tor in every arrangement. The rules name the accounts Tor and Unbound
    // run as, which must exist where the ruleset is loaded; use ones that do.
    let here = Runtime { tor_user: "nobody".into(), unbound_user: "nobody".into(), ..Runtime::default() };
    for (scope, networks, router) in [
        (TorScope::Networks, vec!["Guest".to_string()], RouterTraffic::Direct),
        (TorScope::Networks, vec!["Guest".to_string(), "VPN".to_string()], RouterTraffic::Tor),
        (TorScope::All, vec![], RouterTraffic::Direct),
        (TorScope::All, vec![], RouterTraffic::Tor),
        (TorScope::Off, vec![], RouterTraffic::Tor),
    ] {
        let mut c = everything_on();
        c.tor = Tor { scope, networks, router_traffic: router, direct_ntp: true };
        let issues = lignite_core::validate(&c);
        assert!(!lignite_core::has_errors(&issues), "{issues:?}");
        let listed = load(&nft::render(&c, &here), &[]).unwrap_or_else(|e| panic!("tor {:?}/{:?}: {e}", scope, router));
        if scope != TorScope::Off {
            assert!(listed.contains("redirect to :9040") && listed.contains("only tcp and dns leave"), "{listed}");
        }
        if router == RouterTraffic::Tor {
            assert!(listed.contains("chain output_nat") && listed.contains("nothing else leaves directly"), "{listed}");
        }
    }

    // Inline IPS variant.
    let mut ips = everything_on();
    ips.ids.enabled = true;
    ips.ids.mode = IdsMode::Ips;
    let listed = load(&nft::render(&ips, &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("{e}"));
    assert!(listed.contains("queue flags bypass to 0") && !listed.contains("flowtable"), "{listed}");

    // IPv6 in every arrangement: alone, with a portal network, with one
    // network behind Tor, with a network opted out, and with flow offload.
    for (label, tor_guest, opt_out_iot) in [("plain", false, false), ("tor network", true, false), ("opt-out", false, true)] {
        let mut c = everything_on();
        c.ipv6.enabled = true;
        if tor_guest {
            c.tor = Tor { scope: TorScope::Networks, networks: vec!["IoT".into()], router_traffic: RouterTraffic::Direct, direct_ntp: true };
        }
        if opt_out_iot {
            c.networks.iter_mut().find(|n| n.name == "IoT").unwrap().ipv6 = false;
        }
        let issues = lignite_core::validate(&c);
        assert!(!lignite_core::has_errors(&issues), "{issues:?}");
        let listed = load(&nft::render(&c, &here), &[]).unwrap_or_else(|e| panic!("ipv6 {label}: {e}"));
        for needle in ["nd-router-solicit", "udp sport 547 udp dport 546", "ipv6: not on this network"] {
            assert!(listed.contains(needle), "ipv6 {label}: kernel listing lacks {needle}:\n{listed}");
        }
        assert!(!listed.contains("ipv6 is not routed"), "{listed}");
    }
    let mut c = everything_on();
    c.ipv6.enabled = true;
    let listed = load(&nft::render(&c, &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("ipv6 with offload: {e}"));
    assert!(listed.contains("flow add @ft") && listed.contains("ipv6: not on this network"), "{listed}");
    // Off: the kernel is told plainly that IPv6 is not routed.
    let listed = load(&nft::render(&everything_on(), &Runtime::default()), &[]).unwrap_or_else(|e| panic!("{e}"));
    assert!(listed.contains("ipv6 is not routed") && !listed.contains("dport 546"), "{listed}");
}
