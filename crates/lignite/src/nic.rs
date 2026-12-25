//! Hardware settings of the network ports that the configuration files alone
//! cannot guarantee.
//!
//! A port's receive ring is where arriving packets wait until the kernel
//! collects them. Many cards default to a few hundred slots. At 10 Gb/s that
//! fills in well under a millisecond, which is less time than a processor in
//! a deep idle state needs to wake up, so an idle router drops the start of a
//! burst (`rx_missed_errors`). A larger ring costs a little memory and ends
//! that. The same size is written to a systemd `.link` drop-in
//! (`render::LINK_DROPIN`) so it is in place from boot; this module makes it
//! true right now, and on ports the drop-in does not reach.

use crate::sys::Sys;
use lignite_core::config::Config;
use lignite_core::render::RX_RING;

/// The maximum and current receive-ring sizes from `ethtool -g`.
pub fn parse_rings(text: &str) -> Option<(u32, u32)> {
    let mut current_section = false;
    let (mut max, mut current) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Pre-set maximums") {
            current_section = false;
        } else if line.starts_with("Current hardware settings") {
            current_section = true;
        } else if let Some(value) = line.strip_prefix("RX:") {
            let value = value.trim().parse::<u32>().ok();
            if current_section {
                current = current.or(value);
            } else {
                max = max.or(value);
            }
        }
    }
    Some((max?, current?))
}

/// The size to set, if the ring is smaller than wanted and the card can do better.
pub fn target(max: u32, current: u32) -> Option<u32> {
    let goal = RX_RING.min(max);
    (current < goal).then_some(goal)
}

/// The hardware ports that carry a network: VLANs and tunnels have no ring of their own.
pub fn ports(cfg: &Config) -> Vec<String> {
    let mut ports: Vec<String> = cfg.networks.iter().map(|n| n.interface.clone()).collect();
    ports.sort();
    ports.dedup();
    ports
}

/// Enlarges a port's receive ring when it is too small. Returns what was
/// done, for the log; `None` when nothing needed doing or the port has no
/// ring to set (USB adapters, virtual ports).
pub fn ensure_rx_ring(sys: &Sys, port: &str) -> Option<String> {
    if !sys.has("ethtool") || !sys.exists(&format!("/sys/class/net/{port}")) {
        return None;
    }
    let (max, current) = parse_rings(&sys.run("ethtool", &["-g", port]).stdout)?;
    let size = target(max, current)?;
    // Changing the ring restarts the port: the link drops for a second or two.
    let out = sys.run("ethtool", &["-G", port, "rx", &size.to_string()]);
    Some(if out.ok {
        format!("receive buffer of {port} enlarged from {current} to {size} packets (the port restarts briefly)")
    } else {
        format!("could not enlarge the receive buffer of {port} from {current} to {size} packets: {}", out.reason())
    })
}

/// The lines of a `.network` file that decide whether, and which, share of
/// the provider's IPv6 block its network gets. Two files that agree here
/// leave the block where it is.
pub fn delegation(network_file: &str) -> Vec<&str> {
    network_file.lines().filter(|l| l.starts_with("DHCPPrefixDelegation=") || l.starts_with("SubnetId=")).collect()
}

/// How many public (global) IPv6 addresses `ip -json -6 addr show dev PORT scope global` lists.
pub fn count_global6(json: &str) -> usize {
    let Ok(serde_json::Value::Array(links)) = serde_json::from_str::<serde_json::Value>(json) else { return 0 };
    links.iter().filter_map(|l| l["addr_info"].as_array()).map(|a| a.iter().filter(|i| i["scope"] == "global").count()).sum()
}

/// The routes to public IPv6 networks in `ip -json -6 route show dev PORT`:
/// everything but the link-local network, multicast and a default route.
pub fn global_routes6(json: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(routes)) = serde_json::from_str::<serde_json::Value>(json) else { return vec![] };
    routes
        .iter()
        .filter_map(|r| r["dst"].as_str())
        .filter(|dst| dst.contains(':') && !dst.starts_with("fe80") && !dst.starts_with("ff"))
        .map(str::to_string)
        .collect()
}

/// Takes public IPv6 addresses, and the routes to their networks, off a
/// local network that does not take part in IPv6. Returns what was done, for
/// the log.
///
/// Lignite only ever puts these there by handing the network a share of the
/// provider's block. When the network stops taking part (the block moved to
/// another network, the network was opted out, or IPv6 was switched off)
/// systemd-networkd leaves both in place until they expire, and the route
/// outlives the address. The router then has two routes for one block and
/// sends half of the answers out of the wrong port, where the firewall
/// rightly drops them: IPv6 that works for some connections and not others.
pub fn clear_stale_ipv6(sys: &Sys, port: &str) -> Option<String> {
    if !sys.exec || !sys.exists(&format!("/sys/class/net/{port}")) {
        return None;
    }
    let addresses = count_global6(&sys.run("ip", &["-json", "-6", "addr", "show", "dev", port, "scope", "global"]).stdout);
    let mut failed = vec![];
    if addresses > 0 {
        let out = sys.run("ip", &["-6", "addr", "flush", "dev", port, "scope", "global"]);
        if !out.ok {
            failed.push(out.reason());
        }
    }
    // Read after the addresses are gone: the kernel removes the routes it
    // added for them itself, and what is left was installed separately.
    let routes = global_routes6(&sys.run("ip", &["-json", "-6", "route", "show", "dev", port]).stdout);
    for dst in &routes {
        let out = sys.run("ip", &["-6", "route", "del", dst, "dev", port]);
        if !out.ok {
            failed.push(out.reason());
        }
    }
    if addresses == 0 && routes.is_empty() {
        return None;
    }
    Some(if failed.is_empty() {
        format!("removed what was left on {port} from when it took part in IPv6 ({addresses} address{}, {} route{})", if addresses == 1 { "" } else { "es" }, routes.len(), if routes.len() == 1 { "" } else { "s" })
    } else {
        format!("could not fully remove what was left on {port} from when it took part in IPv6: {}", failed.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // As printed by an Intel X710 port.
    const X710: &str = "Ring parameters for enp1s0f0np0:\nPre-set maximums:\nRX:\t\t\t8160\nRX Mini:\t\tn/a\nRX Jumbo:\t\tn/a\nTX:\t\t\t8160\nTX push buff len:\tn/a\nCurrent hardware settings:\nRX:\t\t\t512\nRX Mini:\t\tn/a\nRX Jumbo:\t\tn/a\nTX:\t\t\t512\nRX Buf Len:\t\tn/a\nCQE Size:\t\tn/a\nTX Push:\t\toff\nRX Push:\t\toff\nTX push buff len:\tn/a\nTCP data split:\t\tn/a\n";

    #[test]
    fn reads_the_ring_sizes() {
        assert_eq!(parse_rings(X710), Some((8160, 512)));
        assert_eq!(parse_rings(&X710.replace("RX:\t\t\t512", "RX:\t\t\t4096")), Some((8160, 4096)));
        // A port without a ring to set: nothing to parse, nothing to do.
        assert_eq!(parse_rings("netlink error: Operation not supported\n"), None);
        assert_eq!(parse_rings("Ring parameters for x:\nPre-set maximums:\nRX:\t\tn/a\nCurrent hardware settings:\nRX:\t\tn/a\n"), None);
        assert_eq!(parse_rings(""), None);
    }

    #[test]
    fn enlarges_only_what_is_too_small() {
        assert_eq!(target(8160, 512), Some(RX_RING));
        assert_eq!(target(8160, RX_RING), None, "already there");
        assert_eq!(target(8160, 8160), None, "never shrinks a ring someone made larger");
        assert_eq!(target(1024, 256), Some(1024), "a card that cannot reach the goal gets its maximum");
        assert_eq!(target(1024, 1024), None);
    }

    #[test]
    fn counts_leftover_public_addresses() {
        // As printed for a port that kept a share of the provider's block: one public address, one link-local.
        let left = r#"[{"ifindex":5,"ifname":"enx9cebe8a6f2bc","addr_info":[{"family":"inet6","local":"2001:db8:35f::1","prefixlen":64,"scope":"global","dynamic":true,"mngtmpaddr":true,"valid_life_time":2458}]}]"#;
        assert_eq!(count_global6(left), 1);
        assert_eq!(count_global6("[]"), 0);
        assert_eq!(count_global6(r#"[{"ifname":"lan0","addr_info":[]}]"#), 0);
        assert_eq!(count_global6(r#"[{"ifname":"lan0","addr_info":[{"local":"fe80::1","scope":"link"}]}]"#), 0);
        assert_eq!(count_global6(""), 0);
        // The route to the block outlives the address; the link-local network and a default route are not ours to remove.
        let routes = r#"[{"dst":"2001:db8:35f::/64","protocol":"kernel","metric":256,"expires":2379},{"dst":"fe80::/64","protocol":"kernel","metric":256},{"dst":"default","gateway":"fe80::1"},{"dst":"ff00::/8","metric":256}]"#;
        assert_eq!(global_routes6(routes), ["2001:db8:35f::/64"]);
        assert!(global_routes6("[]").is_empty() && global_routes6("").is_empty());
        // Dry runs and scratch roots never touch a port.
        assert_eq!(clear_stale_ipv6(&Sys::new(None, false), "lo"), None);
    }

    #[test]
    fn notices_when_a_network_gets_a_different_share() {
        let first = "[Network]\nAddress=192.168.11.1/24\nDHCPPrefixDelegation=yes\nIPv6SendRA=yes\n\n[DHCPPrefixDelegation]\nUplinkInterface=:auto\nSubnetId=0\n";
        let second = first.replace("SubnetId=0", "SubnetId=1");
        let none = "[Network]\nAddress=192.168.11.1/24\nIPv6AcceptRA=no\n";
        assert_eq!(delegation(first), ["DHCPPrefixDelegation=yes", "SubnetId=0"]);
        assert_ne!(delegation(first), delegation(&second), "moved down the order");
        assert_ne!(delegation(first), delegation(none), "stopped taking part");
        assert!(delegation(none).is_empty());
        // Anything else changing in the file is not a move of the block.
        assert_eq!(delegation(first), delegation(&first.replace("192.168.11.1/24", "192.168.12.1/24")));
    }

    #[test]
    fn one_entry_per_hardware_port() {
        let mut cfg = Config::starter("wan0", "lan0", "192.168.11.1/24");
        let mut vlan = cfg.networks[1].clone();
        vlan.name = "Guest".into();
        vlan.vlan = Some(20);
        vlan.address = Some("192.168.20.1/24".into());
        cfg.networks.push(vlan);
        assert_eq!(ports(&cfg), ["lan0", "wan0"]);
        // Dry runs and scratch roots never touch a port.
        assert_eq!(ensure_rx_ring(&Sys::new(None, false), "lo"), None);
    }
}
