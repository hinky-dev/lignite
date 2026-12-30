//! Small address and syntax helpers. Everything that ends up inside a generated
//! config file is checked by one of these first, so user input can never inject
//! extra directives into nftables, dnsmasq, unbound, samba or systemd files.

use std::net::{Ipv4Addr, Ipv6Addr};

/// An IPv4 address with a prefix length, e.g. `192.168.10.1/24`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr4 {
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl Cidr4 {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, p) = s.split_once('/')?;
        let addr = parse_ipv4(a)?;
        if p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let prefix: u8 = p.parse().ok()?;
        (prefix <= 32).then_some(Self { addr, prefix })
    }

    fn mask(&self) -> u32 {
        if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - self.prefix as u32)
        }
    }

    pub fn netmask(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.mask())
    }

    pub fn network(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) & self.mask())
    }

    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) | !self.mask())
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & self.mask() == u32::from(self.network())
    }

    pub fn overlaps(&self, other: &Cidr4) -> bool {
        self.contains(other.network()) || other.contains(self.network())
    }

    /// `192.168.10.0/24` for `192.168.10.1/24`.
    pub fn network_string(&self) -> String {
        format!("{}/{}", self.network(), self.prefix)
    }

    /// True when `addr` is usable as a host address inside this subnet.
    pub fn is_host_address(&self) -> bool {
        self.prefix >= 31 || (self.addr != self.network() && self.addr != self.broadcast())
    }
}

/// Strict dotted-quad parser: no leading zeros, no shorthand forms.
pub fn parse_ipv4(s: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if p.len() > 1 && p.starts_with('0') {
            return None;
        }
        out[i] = p.parse().ok()?;
    }
    Some(Ipv4Addr::from(out))
}

/// A single IPv4 address or an IPv4 CIDR; returned normalised.
pub fn parse_ipv4_or_cidr(s: &str) -> Option<String> {
    if let Some(ip) = parse_ipv4(s) {
        return Some(ip.to_string());
    }
    Cidr4::parse(s).map(|c| format!("{}/{}", c.addr, c.prefix))
}

/// A single IPv6 address or an IPv6 network; returned in its shortest form.
/// An address with a zone (`fe80::1%eth0`) is not one a rule can name.
pub fn parse_ipv6_or_cidr(s: &str) -> Option<String> {
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    if !addr.contains(':') {
        return None;
    }
    let ip: Ipv6Addr = addr.parse().ok()?;
    match prefix {
        None => Some(ip.to_string()),
        Some(p) => {
            if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let bits: u8 = p.parse().ok()?;
            (bits <= 128).then(|| format!("{ip}/{bits}"))
        }
    }
}

/// Whether an address a rule names is an IPv6 one. Anything that is not is
/// matched as IPv4.
pub fn is_ipv6(address: &str) -> bool {
    address.contains(':')
}

/// Longest interface name the kernel accepts (IFNAMSIZ minus the terminator).
pub const IFNAME_MAX: usize = 15;

/// Linux interface name: 1–15 characters from a conservative set.
pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= IFNAME_MAX
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Zone / network name shown in the UI and used as a dnsmasq tag.
pub fn valid_zone_name(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic())
        && s.len() <= 24
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !s.eq_ignore_ascii_case("any")
}

/// Identifier used for rules, hosts and shares.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// DNS name (hostname or domain). Underscores are tolerated for service labels.
pub fn valid_domain(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

/// Single-label host name.
pub fn valid_hostname(s: &str) -> bool {
    valid_domain(s) && !s.contains('.') && !s.contains('_')
}

/// `aa:bb:cc:dd:ee:ff`
pub fn valid_mac(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A WireGuard key: 32 bytes, standard base64 (44 characters ending in `=`).
pub fn valid_wg_key(s: &str) -> bool {
    s.len() == 44
        && s.ends_with('=')
        && !s[..43].contains('=')
        && s[..43]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}

/// Free text that is safe to put on one line of a config file or inside a
/// double-quoted nftables/samba string.
pub fn safe_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | ',' | ':' | '/' | '(' | ')' | '+'))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Absolute filesystem path made of unsurprising characters.
pub fn valid_path(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 255
        && !s.split('/').any(|c| c == "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.' | b' '))
}

/// Unix / samba account name.
pub fn valid_user(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_lowercase() || b == b'_' || b == b'@')
        && s.len() <= 32
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'@')
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ports {
    Any,
    Single(u16),
    Range(u16, u16),
}

impl Ports {
    /// `Any`, `443` or `8000-8100`.
    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("any") {
            return Some(Ports::Any);
        }
        let one = |p: &str| -> Option<u16> {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse::<u16>().ok().filter(|n| *n >= 1)
        };
        match s.split_once('-') {
            None => one(s).map(Ports::Single),
            Some((a, b)) => {
                let (a, b) = (one(a)?, one(b)?);
                (a < b).then_some(Ports::Range(a, b))
            }
        }
    }

    pub fn nft(&self) -> Option<String> {
        match self {
            Ports::Any => None,
            Ports::Single(p) => Some(p.to_string()),
            Ports::Range(a, b) => Some(format!("{a}-{b}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr_math() {
        let c = Cidr4::parse("192.168.10.1/24").unwrap();
        assert_eq!(c.network().to_string(), "192.168.10.0");
        assert_eq!(c.broadcast().to_string(), "192.168.10.255");
        assert_eq!(c.netmask().to_string(), "255.255.255.0");
        assert!(c.contains("192.168.10.200".parse().unwrap()));
        assert!(!c.contains("192.168.11.1".parse().unwrap()));
        assert!(c.is_host_address());
        assert!(!Cidr4::parse("192.168.10.0/24").unwrap().is_host_address());
        assert!(c.overlaps(&Cidr4::parse("192.168.0.1/16").unwrap()));
        assert!(!c.overlaps(&Cidr4::parse("192.168.20.1/24").unwrap()));
    }

    #[test]
    fn rejects_malformed_input() {
        for bad in ["999.1.1.1", "1.2.3", "01.2.3.4", "hello", "1.2.3.4 ", "1.2.3.4\n"] {
            assert!(parse_ipv4(bad).is_none(), "{bad}");
        }
        for bad in ["1.2.3.4/33", "1.2.3.4/", "1.2.3.4/2x", "1.2.3.4/024"] {
            assert!(Cidr4::parse(bad).is_none(), "{bad}");
        }
        for bad in ["0", "65536", "22x", "-1", "90-80", "80-", "1-2-3"] {
            assert!(Ports::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(Ports::parse("Any"), Some(Ports::Any));
        assert_eq!(Ports::parse("8000-8100"), Some(Ports::Range(8000, 8100)));
        assert!(!valid_ifname("eth0; reboot"));
        assert!(!valid_ifname("averyveryverylongname"));
        assert!(valid_ifname("enp1s0f1.20"));
        assert!(!valid_domain("bad domain"));
        assert!(!valid_domain("a..b"));
        assert!(valid_domain("ads.example.com"));
        assert!(valid_mac("aa:bb:cc:00:11:22"));
        assert!(!valid_mac("aa:bb:cc:00:11"));
        assert!(!valid_path("/srv/../etc"));
        assert!(!valid_path("/srv/x\n[evil]"));
        assert_eq!(safe_text("Guest \"web\"\naccess", 40), "Guest webaccess");
    }

    #[test]
    fn ipv6_addresses_and_networks() {
        assert_eq!(parse_ipv6_or_cidr("2001:0db8:0000:0000:0000:0000:0000:0001").as_deref(), Some("2001:db8::1"));
        assert_eq!(parse_ipv6_or_cidr("2606:4700::/32").as_deref(), Some("2606:4700::/32"));
        assert_eq!(parse_ipv6_or_cidr("::1/128").as_deref(), Some("::1/128"));
        for bad in ["192.0.2.1", "192.0.2.0/24", "2001:db8::1/129", "2001:db8::1/", "2001:db8::1/6x", "2001:db8::1/0064", "fe80::1%eth0", "2001:db8::g", "::1 ", "::1; drop", ""] {
            assert!(parse_ipv6_or_cidr(bad).is_none(), "{bad}");
        }
        assert!(is_ipv6("2001:db8::1") && !is_ipv6("192.0.2.1"));
    }
}
