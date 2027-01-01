//! Feeds generated rulesets to the real `nft` parser inside a throwaway user
//! and network namespace, so no privileges are needed and nothing on the host
//! changes. Skipped when `nft`, `ip` or unprivileged namespaces are missing.

use lignite_core::config::*;
use lignite_core::plugin::{Answer, Contributions, Effects, Exempt, FirewallRequest, Proto, Traffic};
use lignite_core::{nft, Config, Resolved, Runtime};
use std::process::Command;

/// The configuration with no plugin taking part.
fn plain(cfg: &Config) -> Resolved<'_> {
    Resolved::without_plugins(cfg)
}

/// Every kind of request a plugin can make of the firewall, the way a
/// transparent proxy would: some networks sent through it, optionally with
/// the router's own traffic. The rules name an account, which must exist
/// where the ruleset is loaded; `nobody` does.
fn proxied<'a>(cfg: &'a Config, networks: &[&str], every_network: bool, router_too: bool) -> Resolved<'a> {
    let zones: Vec<String> = networks.iter().map(|n| n.to_string()).collect();
    let mut firewall = vec![];
    if !zones.is_empty() {
        let dns = if every_network { Traffic::DnsElsewhere } else { Traffic::Dns };
        firewall.push(FirewallRequest::Redirect { zones: zones.clone(), traffic: dns, port: if every_network { 53 } else { 9053 }, comment: "proxy: dns".into() });
        firewall.push(FirewallRequest::Redirect { zones: zones.clone(), traffic: Traffic::TcpTo { net: "10.192.0.0/10".into() }, port: 9040, comment: "proxy: mapped addresses".into() });
        firewall.push(FirewallRequest::Redirect { zones: zones.clone(), traffic: Traffic::InternetTcp, port: 9040, comment: "proxy: all tcp".into() });
        firewall.push(FirewallRequest::Open { zones: zones.clone(), port: 9040, protocol: Proto::Tcp, label: "proxy".into() });
        firewall.push(FirewallRequest::Open { zones: zones.clone(), port: 9053, protocol: Proto::Both, label: "proxy dns".into() });
        firewall.push(FirewallRequest::Open { zones: zones.clone(), port: 9054, protocol: Proto::Udp, label: "proxy udp".into() });
        firewall.push(FirewallRequest::NoDirectInternet { zones: zones.clone(), comment: "proxy: only tcp and dns leave".into() });
    }
    if router_too {
        firewall.push(FirewallRequest::LockRouterEgress {
            port: 9040,
            exempt: vec![Exempt { account: "nobody".into(), comment: "the proxy's own connections".into() }],
            ntp: Some("time sync, which the proxy cannot carry".into()),
            redirect_comment: "proxy: router's own connections".into(),
            comment: "proxy: nothing else leaves directly".into(),
        });
    }
    let effects = Effects { no_ipv6_zones: zones, ipv6_off: (every_network || router_too).then(|| "the proxy carries no IPv6".to_string()), ..Effects::default() };
    let mut ext = Contributions::default();
    ext.add(cfg, "proxy", true, Answer { firewall, effects, ..Answer::default() });
    assert_eq!(ext.ensure_complete(), Ok(()));
    Resolved { cfg, ext, platform: Default::default() }
}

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
    c.devices.identify = true;
    c.traffic.enabled = true;
    c.media.networks = vec!["LAN".into(), "IoT".into()];
    c.media.folders = vec![MediaFolder { path: "/srv/media".into(), kind: MediaKind::All }];
    c.vpn.wireguard = vec![WgTunnel { name: "VPN".into(), interface: "wg0".into(), address: "10.90.0.1/24".into(), listen_port: 51820, management: true, peers: vec![] }];
    c.networks[0].ping = true;
    c.system.management_interfaces = vec!["wlan0".into(), "usb0".into()];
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
    c.rules.push(Rule {
        id: "v6-block".into(),
        name: "One address out there".into(),
        source: "LAN".into(),
        destination: "WAN".into(),
        protocol: Protocol::Tcp,
        port: "443".into(),
        action: Action::Block,
        enabled: true,
        source_host: None,
        destination_host: None,
        source_address: None,
        destination_address: Some("2001:db8:85a3::8a2e:370:7334".into()),
        nat: None,
        log: false,
    });
    c.rules.push(Rule {
        id: "v6-net".into(),
        name: "A network out there".into(),
        source: "WAN".into(),
        destination: ANY.into(),
        protocol: Protocol::Any,
        port: ANY.into(),
        action: Action::Block,
        enabled: true,
        source_host: None,
        destination_host: None,
        source_address: Some("2001:db8::/32".into()),
        destination_address: None,
        nat: None,
        log: true,
    });
    let issues = lignite_core::validate(&plain(&c));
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
        load(&nft::render(&plain(&cfg), &Runtime::default()), &[]).unwrap_or_else(|e| panic!("{e}"));
    }

    // Live variant with flowtable and signed-in portal clients.
    let cfg = everything_on();
    let rt = Runtime { flow_devices: vec!["enp1s0f0".into(), "enp1s0f1".into(), "enp1s0f1.30".into()], portal_sessions: vec![("192.168.20.50".parse().unwrap(), 900), ("192.168.20.51".parse().unwrap(), 5)] };
    let listed = load(&nft::render(&plain(&cfg), &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("{e}"));
    // With the history of connections on, the fast path counts what passes.
    let fast_path = listed.split("flowtable ft {").nth(1).and_then(|rest| rest.split('}').nth(1).map(|_| rest.split("\n\t}").next().unwrap_or(""))).unwrap_or("");
    assert!(fast_path.contains("counter"), "the flowtable does not count:\n{listed}");
    for needle in ["flowtable ft", "flow add @ft", "192.168.20.50", "dnat ip to 192.168.10.20:443", "masquerade", "redirect to :8480", "rule:fw-game"] {
        assert!(listed.contains(needle), "kernel listing lacks {needle}:\n{listed}");
    }

    // Every kind of plugin request, in the arrangements a transparent proxy
    // such as Tor makes them.
    let c = everything_on();
    let lans = ["LAN", "Guest", "IoT", "VPN"];
    for (label, networks, every_network, router_too) in [("one network", &["Guest"][..], false, false), ("two networks and the router", &["Guest", "VPN"][..], false, true), ("every network", &lans[..], true, false), ("everything", &lans[..], true, true), ("the router alone", &[][..], false, true)] {
        let r = proxied(&c, networks, every_network, router_too);
        let issues = lignite_core::validate(&r);
        assert!(!lignite_core::has_errors(&issues), "{issues:?}");
        let listed = load(&nft::render(&r, &Runtime::default()), &[]).unwrap_or_else(|e| panic!("proxy, {label}: {e}"));
        if !networks.is_empty() {
            assert!(listed.contains("redirect to :9040") && listed.contains("only tcp and dns leave"), "{listed}");
        }
        if router_too {
            assert!(listed.contains("chain output_nat") && listed.contains("nothing else leaves directly"), "{listed}");
        }
    }

    // Inline IPS variant.
    let mut ips = everything_on();
    ips.ids.enabled = true;
    ips.ids.mode = IdsMode::Ips;
    let listed = load(&nft::render(&plain(&ips), &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("{e}"));
    assert!(listed.contains("queue flags bypass to 0") && !listed.contains("flowtable"), "{listed}");

    // IPv6 in every arrangement: alone, with a portal network, with one
    // network behind a proxy, with a network opted out, and with flow offload.
    for (label, proxy_iot, opt_out_iot) in [("plain", false, false), ("proxied network", true, false), ("opt-out", false, true)] {
        let mut c = everything_on();
        c.ipv6.enabled = true;
        if opt_out_iot {
            c.networks.iter_mut().find(|n| n.name == "IoT").unwrap().ipv6 = false;
        }
        let r = if proxy_iot { proxied(&c, &["IoT"], false, false) } else { plain(&c) };
        let issues = lignite_core::validate(&r);
        assert!(!lignite_core::has_errors(&issues), "{issues:?}");
        let listed = load(&nft::render(&r, &Runtime::default()), &[]).unwrap_or_else(|e| panic!("ipv6 {label}: {e}"));
        for needle in ["nd-router-solicit", "udp sport 547 udp dport 546", "ipv6: not on this network"] {
            assert!(listed.contains(needle), "ipv6 {label}: kernel listing lacks {needle}:\n{listed}");
        }
        assert!(!listed.contains("ipv6 is not routed"), "{listed}");
    }
    let mut c = everything_on();
    c.ipv6.enabled = true;
    let listed = load(&nft::render(&plain(&c), &rt), &["enp1s0f0", "enp1s0f1", "enp1s0f1.30"]).unwrap_or_else(|e| panic!("ipv6 with offload: {e}"));
    assert!(listed.contains("flow add @ft") && listed.contains("ipv6: not on this network"), "{listed}");
    // Off: the kernel is told plainly that IPv6 is not routed.
    let listed = load(&nft::render(&plain(&everything_on()), &Runtime::default()), &[]).unwrap_or_else(|e| panic!("{e}"));
    assert!(listed.contains("ipv6 is not routed") && !listed.contains("dport 546"), "{listed}");
}
