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
