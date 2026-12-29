//! The vendor of a network card, from the first half of its hardware address.
//!
//! The list is the IEEE's, as packaged by Debian (`ieee-data`, or `hwdata`);
//! Lignite reads it and ships none of its own. Without the package there are
//! simply no vendor names.

use crate::sys::Sys;
use std::collections::HashMap;

/// Where the IEEE list is found, newest first: `ieee-data` keeps an updated
/// copy under /var/lib.
const SOURCES: &[&str] = &["/var/lib/ieee-data/oui.txt", "/usr/share/ieee-data/oui.txt", "/usr/share/hwdata/oui.txt", "/usr/share/misc/oui.txt"];
/// What installing the list takes on Debian.
pub const PACKAGE: &str = "ieee-data";

#[derive(Default)]
pub struct Vendors(HashMap<[u8; 3], String>);

impl Vendors {
    /// Reads the first list that exists. An empty result is not an error.
    pub fn load(sys: &Sys) -> Self {
        SOURCES.iter().find_map(|p| sys.read(p)).map(|text| Self::parse(&text)).unwrap_or_default()
    }

    pub fn installed(sys: &Sys) -> bool {
        SOURCES.iter().any(|p| sys.exists(p))
    }

    /// The IEEE file names each block twice; the `(hex)` line is
    /// `28-6F-B9   (hex)\t\tNokia Shanghai Bell Co., Ltd.`.
    pub fn parse(text: &str) -> Self {
        let mut map = HashMap::new();
        for line in text.lines() {
            let Some((prefix, name)) = line.split_once("(hex)") else { continue };
            let mut bytes = [0u8; 3];
            let mut parts = prefix.trim().split('-');
            let ok = bytes.iter_mut().all(|b| parts.next().and_then(|p| u8::from_str_radix(p, 16).ok()).map(|v| *b = v).is_some());
            let name = name.trim();
            if ok && parts.next().is_none() && !name.is_empty() {
                map.insert(bytes, tidy(name));
            }
        }
        Vendors(map)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The vendor of the card with this address (`aa:bb:cc:dd:ee:ff`).
    ///
    /// Phones and laptops often invent an address per network to avoid being
    /// followed around. Those have a bit set that no manufacturer's block
    /// has, and are reported as what they are instead of looked up.
    pub fn lookup(&self, mac: &str) -> Option<String> {
        let mut bytes = [0u8; 3];
        let mut parts = mac.split(':');
        for b in &mut bytes {
            *b = u8::from_str_radix(parts.next()?, 16).ok()?;
        }
        if bytes[0] & 0x02 != 0 {
            return Some("Private address".into());
        }
        self.0.get(&bytes).cloned()
    }
}

/// Company names as people write them, not as registered: no trailing legal
/// forms, and not shouted.
fn tidy(name: &str) -> String {
    const LEGAL: &[&str] = &["inc", "ltd", "llc", "co", "corp", "corporation", "gmbh", "ag", "sa", "limited", "incorporated", "company", "technologies", "technology", "bv", "ab", "oy", "kg", "plc", "pte", "srl", "spa", "nv", "as"];
    let mut s = name.trim().to_string();
    loop {
        s = s.trim_end_matches([',', '.', ' ']).to_string();
        // The last word, however it is joined on: "Foo Co.,Ltd", "Foo, Inc."
        let Some(at) = s.rfind([' ', ',']) else { break };
        let word: String = s[at + 1..].chars().filter(|c| *c != '.').collect::<String>().to_ascii_lowercase();
        if !LEGAL.contains(&word.as_str()) || s[..at].trim_end_matches([',', '.', ' ']).len() < 2 {
            break;
        }
        s.truncate(at);
    }
    // A name written entirely in capitals reads better in title case. Short
    // words are left alone: they are usually initials (IBM, NEC, TP-LINK).
    if s.chars().any(char::is_alphabetic) && !s.chars().any(char::is_lowercase) {
        let title = |w: &str| {
            let mut c = w.chars();
            if w.chars().count() < 5 { w.to_string() } else { c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default() }
        };
        s = s.split(' ').map(|w| w.split('-').map(title).collect::<Vec<_>>().join("-")).collect::<Vec<_>>().join(" ");
    }
    s.chars().filter(|c| !c.is_control()).take(48).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "OUI/MA-L                                                    Organization\ncompany_id                                                  Organization\n\n28-6F-B9   (hex)\t\tNokia Shanghai Bell Co., Ltd.\n286FB9     (base 16)\t\tNokia Shanghai Bell Co., Ltd.\n\t\t\t\tNo.388 Ning Qiao Road\n\n68-05-CA   (hex)\t\tIntel Corporate\n9C-EB-E8   (hex)\t\tBizLink (Kunshan) Co.,Ltd\n00-11-32   (hex)\t\tSynology Incorporated\n00-1B-21   (hex)\t\tINTEL CORPORATION\nF0-9F-C2   (hex)\t\tUbiquiti Inc\nZZ-11-22   (hex)\t\tNot a block\n00-11   (hex)\t\tToo short\n";

    #[test]
    fn names_the_vendor_of_a_card() {
        let v = Vendors::parse(LIST);
        assert_eq!(v.len(), 6, "only well-formed lines count");
        assert_eq!(v.lookup("68:05:ca:7d:5e:cb").as_deref(), Some("Intel Corporate"));
        assert_eq!(v.lookup("00:11:32:aa:bb:cc").as_deref(), Some("Synology"));
        assert_eq!(v.lookup("28:6f:b9:00:00:01").as_deref(), Some("Nokia Shanghai Bell"));
        assert_eq!(v.lookup("9c:eb:e8:a6:f2:bc").as_deref(), Some("BizLink (Kunshan)"));
        assert_eq!(v.lookup("00:1b:21:00:00:00").as_deref(), Some("Intel"));
        assert_eq!(v.lookup("f0:9f:c2:00:00:00").as_deref(), Some("Ubiquiti"));
        // Names as registered, made readable.
        for (registered, shown) in [
            ("GUANGDONG OPPO MOBILE TELECOMMUNICATIONS CORP.,LTD", "Guangdong OPPO Mobile Telecommunications"),
            ("TP-LINK TECHNOLOGIES CO.,LTD.", "TP-LINK"),
            ("ALPSALPINE CO,.LTD", "Alpsalpine"),
            ("NETGEAR", "Netgear"),
            ("IBM Corp", "IBM"),
            ("Allied Telesis, Inc.", "Allied Telesis"),
            ("Check Point Software Technologies", "Check Point Software"),
            ("IEEE Registration Authority", "IEEE Registration Authority"),
            ("Co., Ltd.", "Co"),
        ] {
            assert_eq!(tidy(registered), shown, "{registered}");
        }
        assert_eq!(v.lookup("00:00:5e:00:00:01"), None, "not in the list");
        assert_eq!(v.lookup("nonsense"), None);
    }

    #[test]
    fn invented_addresses_are_called_what_they_are() {
        let v = Vendors::parse(LIST);
        for private in ["02:00:5e:aa:00:10", "da:a1:19:00:00:01", "66:05:ca:7d:5e:cb", "ae:de:48:00:11:22"] {
            assert_eq!(v.lookup(private).as_deref(), Some("Private address"), "{private}");
        }
        // With no list at all, an invented address is still recognisable and nothing else is named.
        let none = Vendors::default();
        assert_eq!(none.lookup("da:a1:19:00:00:01").as_deref(), Some("Private address"));
        assert_eq!(none.lookup("68:05:ca:7d:5e:cb"), None);
    }
}
