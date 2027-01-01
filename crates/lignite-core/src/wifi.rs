//! A Wi-Fi access point on one of the router's own radios: the settings
//! file for `hostapd`, the system's access-point program, and the service
//! Lignite runs it under.
//!
//! An access point is a local network on a wireless interface. Lignite gives
//! the interface its address and serves it DNS and DHCP as it does any other
//! local network; hostapd makes the radio a Wi-Fi network devices can join.
//! The passphrase is kept apart from the configuration (see the daemon's
//! `wifi` module): the file generated here only names the file it is in.

use crate::config::{AccessPoint, Config, Network, NetworkKind, WifiBand, WifiSecurity};
use std::fmt::Write;

pub const PROGRAM: &str = "hostapd";
pub const PACKAGE: &str = "hostapd";
/// One settings file an access point, named after its interface.
pub const HOSTAPD_DIR: &str = "/etc/lignite/hostapd";
/// The passphrases, one file an access point, readable by root only.
pub const SECRETS_DIR: &str = "/etc/lignite/secrets/wifi";
/// The service every access point runs under, once for each interface.
pub const UNIT_TEMPLATE: &str = "lignite-ap@.service";
pub const UNIT_PREFIX: &str = "lignite-ap@";

/// The 5 GHz channels offered: the ones that need no radar detection.
/// The others (52 to 144) make an access point listen for radar for a
/// minute before it may start, and leave the channel when it hears any.
pub const CHANNELS_5: [u16; 9] = [36, 40, 44, 48, 149, 153, 157, 161, 165];

/// The settings file of the access point on an interface.
pub fn conf_path(ifname: &str) -> String {
    format!("{HOSTAPD_DIR}/{ifname}.conf")
}

/// The file the passphrase of an access point is in.
pub fn secret_path(id: &str) -> String {
    format!("{SECRETS_DIR}/{id}.psk")
}

/// The service of the access point on an interface.
pub fn unit(ifname: &str) -> String {
    format!("{UNIT_PREFIX}{ifname}.service")
}

/// The networks that are access points.
pub fn access_points(cfg: &Config) -> impl Iterator<Item = (&Network, &AccessPoint)> {
    cfg.networks.iter().filter(|n| n.kind == NetworkKind::Lan).filter_map(|n| Some((n, n.access_point.as_ref()?)))
}

/// A network name devices can be shown: 1 to 32 bytes, nothing that is not
/// a character, and no space at either end (which nobody could type back).
pub fn valid_ssid(s: &str) -> bool {
    (1..=32).contains(&s.len()) && !s.chars().any(char::is_control) && s.trim() == s
}

/// A passphrase WPA2 takes: 8 to 63 characters of plain ASCII. It is
/// written on a line of its own after a fixed prefix, so it may hold spaces
/// but not begin or end with one; 64 hexadecimal digits would be read as a
/// key rather than a passphrase, and at 63 that cannot happen.
pub fn valid_passphrase(s: &str) -> bool {
    (8..=63).contains(&s.len()) && s.bytes().all(|b| (0x20..=0x7e).contains(&b)) && s.trim() == s
}

/// A two-letter country code, as the radio rules are filed under.
pub fn valid_country(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase())
}

/// An interface whose name can stand in a service's name as it is.
pub fn plain_ifname(s: &str) -> bool {
    crate::net::valid_ifname(s) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether a channel is one of those offered on a band.
pub fn valid_channel(band: WifiBand, channel: u16) -> bool {
    match band {
        WifiBand::Band24 => (1..=13).contains(&channel),
        WifiBand::Band5 => CHANNELS_5.contains(&channel),
    }
}

/// The block of four 20 MHz channels a 5 GHz channel lies in, as
/// (first channel, centre of the block), for the blocks without radar.
fn block_of(channel: u16) -> Option<(u16, u16)> {
    [(36, 42), (149, 155)].into_iter().find(|(first, _)| (*first..*first + 16).contains(&channel))
}

/// Whether a channel can be the main one of a wider channel.
pub fn valid_width(band: WifiBand, channel: u16, width: u16) -> bool {
    match (band, width) {
        (_, 20) => true,
        (WifiBand::Band5, 40 | 80) => block_of(channel).is_some(),
        _ => false,
    }
}

/// The centre frequency of a channel, in MHz.
pub fn frequency(band: WifiBand, channel: u16) -> u32 {
    match band {
        WifiBand::Band24 => 2407 + 5 * u32::from(channel),
        WifiBand::Band5 => 5000 + 5 * u32::from(channel),
    }
}

/// hostapd's settings for an access point. `ifname` is the interface it is
/// on. Everything a person typed goes in as hexadecimal or as a number, so
/// no name can add a line of its own.
pub fn hostapd_conf(header: &str, ifname: &str, ap: &AccessPoint) -> String {
    let mut s = String::from(header);
    let hex: String = ap.ssid.bytes().map(|b| format!("{b:02x}")).collect();
    let _ = writeln!(s, "interface={ifname}\ndriver=nl80211\n# The name, {:?}, as hexadecimal.\nssid2={hex}\nutf8_ssid=1", crate::net::safe_text(&ap.ssid, 32));
    let _ = writeln!(s, "country_code={}\nieee80211d=1", ap.country);
    let _ = writeln!(s, "hw_mode={}\nchannel={}\nieee80211n=1\nwmm_enabled=1", if ap.band == WifiBand::Band5 { "a" } else { "g" }, ap.channel);
    if ap.band == WifiBand::Band5 {
        s.push_str("ieee80211ac=1\n");
        if let (40 | 80, Some((first, centre))) = (ap.width, block_of(ap.channel)) {
            // The second 20 MHz lies above the main channel for the first and
            // third channel of a block, below it for the second and fourth.
            let above = matches!((ap.channel - first) % 8, 0);
            let _ = writeln!(s, "ht_capab=[HT40{}]", if above { '+' } else { '-' });
            if ap.width == 80 {
                let _ = writeln!(s, "vht_oper_chwidth=1\nvht_oper_centr_freq_seg0_idx={centre}");
            }
        }
    }
    if ap.hidden {
        s.push_str("ignore_broadcast_ssid=1\n");
    }
    if ap.isolate {
        s.push_str("ap_isolate=1\n");
    }
    match ap.security {
        WifiSecurity::Wpa2 => {
            let _ = writeln!(s, "auth_algs=1\nwpa=2\nwpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\n# The passphrase is in this file, which only root can read.\nwpa_psk_file={}", secret_path(&ap.id));
        }
        WifiSecurity::Open => s.push_str("# No passphrase: anyone in range can join, and nothing sent is encrypted.\nauth_algs=1\nwpa=0\n"),
    }
    s
}

/// The service an access point runs under. It starts when its interface
/// appears (a USB adapter may be plugged in at any time) and stops when the
/// interface goes. A radio that was switched off by the system's own switch
/// is switched on first.
pub fn unit_template(header: &str) -> String {
    format!(
        "{header}[Unit]\n\
         Description=Wi-Fi access point on %I (Lignite)\n\
         BindsTo=sys-subsystem-net-devices-%i.device\n\
         After=sys-subsystem-net-devices-%i.device\n\
         \n\
         [Service]\n\
         ExecStartPre=-/usr/sbin/rfkill unblock wlan\n\
         ExecStart=/usr/sbin/hostapd {HOSTAPD_DIR}/%I.conf\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=sys-subsystem-net-devices-%i.device\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap() -> AccessPoint {
        AccessPoint { id: "ap1".into(), ssid: "Home".into(), band: WifiBand::Band24, channel: 6, width: 20, country: "US".into(), security: WifiSecurity::Wpa2, hidden: false, isolate: false }
    }

    #[test]
    fn what_may_be_typed() {
        assert!(valid_ssid("Home") && valid_ssid("Café du Nord") && valid_ssid("a") && valid_ssid(&"x".repeat(32)));
        assert!(!valid_ssid("") && !valid_ssid(&"x".repeat(33)) && !valid_ssid(" Home") && !valid_ssid("Home ") && !valid_ssid("Ho\nme") && !valid_ssid("Ho\tme"));
        assert!(!valid_ssid(&"é".repeat(17)), "32 bytes, not 32 characters");
        assert!(valid_passphrase("correct horse") && valid_passphrase(&"x".repeat(63)) && valid_passphrase("a'b\"c\\d#e"));
        assert!(!valid_passphrase("short") && !valid_passphrase(&"x".repeat(64)) && !valid_passphrase(" leading1") && !valid_passphrase("trailing1 ") && !valid_passphrase("new\nline99") && !valid_passphrase("caféteria"));
        assert!(valid_country("US") && valid_country("NL") && !valid_country("us") && !valid_country("USA") && !valid_country("00") && !valid_country(""));
        assert!(plain_ifname("wlan1") && plain_ifname("wlx00c0ca123456") && plain_ifname("wl_ap") && !plain_ifname("wl-ap") && !plain_ifname("wlan0.10") && !plain_ifname(""));
    }

    #[test]
    fn channels_and_widths() {
        assert!(valid_channel(WifiBand::Band24, 1) && valid_channel(WifiBand::Band24, 13) && !valid_channel(WifiBand::Band24, 0) && !valid_channel(WifiBand::Band24, 14) && !valid_channel(WifiBand::Band24, 36));
        assert!(valid_channel(WifiBand::Band5, 36) && valid_channel(WifiBand::Band5, 165) && !valid_channel(WifiBand::Band5, 52) && !valid_channel(WifiBand::Band5, 100) && !valid_channel(WifiBand::Band5, 6));
        assert!(valid_width(WifiBand::Band24, 6, 20) && !valid_width(WifiBand::Band24, 6, 40) && !valid_width(WifiBand::Band24, 6, 80));
        assert!(valid_width(WifiBand::Band5, 36, 80) && valid_width(WifiBand::Band5, 161, 40) && valid_width(WifiBand::Band5, 165, 20));
        assert!(!valid_width(WifiBand::Band5, 165, 40) && !valid_width(WifiBand::Band5, 165, 80) && !valid_width(WifiBand::Band5, 36, 160) && !valid_width(WifiBand::Band5, 36, 0));
        assert_eq!([frequency(WifiBand::Band24, 1), frequency(WifiBand::Band24, 6), frequency(WifiBand::Band24, 13), frequency(WifiBand::Band5, 36), frequency(WifiBand::Band5, 165)], [2412, 2437, 2472, 5180, 5825]);
    }

    #[test]
    fn the_settings_hostapd_is_given() {
        let conf = hostapd_conf("# head\n", "wlan1", &ap());
        assert!(conf.starts_with("# head\ninterface=wlan1\ndriver=nl80211\n"), "{conf}");
        for line in ["ssid2=486f6d65", "country_code=US", "hw_mode=g", "channel=6", "ieee80211n=1", "wpa=2", "wpa_key_mgmt=WPA-PSK", "rsn_pairwise=CCMP", "wpa_psk_file=/etc/lignite/secrets/wifi/ap1.psk"] {
            assert!(conf.lines().any(|l| l == line), "{line} is missing from:\n{conf}");
        }
        assert!(!conf.contains("ieee80211ac") && !conf.contains("ht_capab") && !conf.contains("ap_isolate") && !conf.contains("ignore_broadcast_ssid"));

        // A name cannot add a line of its own, in the setting or in the comment beside it.
        let conf = hostapd_conf("", "wlan1", &AccessPoint { ssid: "x\nwpa=0".into(), ..ap() });
        assert!(!conf.lines().any(|l| l == "wpa=0"), "{conf}");

        // 5 GHz, and the wider channels: where the second half lies, and the centre of the four.
        let five = |channel, width| hostapd_conf("", "wlan1", &AccessPoint { band: WifiBand::Band5, channel, width, ..ap() });
        let plain = five(36, 20);
        assert!(plain.contains("hw_mode=a\nchannel=36\n") && plain.contains("ieee80211ac=1") && !plain.contains("ht_capab") && !plain.contains("vht_oper"));
        for (channel, sign) in [(36, '+'), (40, '-'), (44, '+'), (48, '-'), (149, '+'), (153, '-'), (157, '+'), (161, '-')] {
            let conf = five(channel, 40);
            assert!(conf.contains(&format!("ht_capab=[HT40{sign}]\n")) && !conf.contains("vht_oper"), "channel {channel}:\n{conf}");
        }
        assert!(five(44, 80).contains("ht_capab=[HT40+]\nvht_oper_chwidth=1\nvht_oper_centr_freq_seg0_idx=42\n"));
        assert!(five(161, 80).contains("ht_capab=[HT40-]\nvht_oper_chwidth=1\nvht_oper_centr_freq_seg0_idx=155\n"));
        assert!(!five(165, 80).contains("ht_capab"), "165 stands alone");

        // Hidden, with its devices kept apart, and without a passphrase.
        let conf = hostapd_conf("", "wlan1", &AccessPoint { hidden: true, isolate: true, security: WifiSecurity::Open, ..ap() });
        assert!(conf.contains("ignore_broadcast_ssid=1\n") && conf.contains("ap_isolate=1\n") && conf.contains("wpa=0\n") && !conf.contains("wpa_psk_file") && !conf.contains("wpa_key_mgmt"), "{conf}");
    }

    #[test]
    fn the_service_follows_its_interface() {
        let unit = unit_template("# head\n");
        assert!(unit.contains("BindsTo=sys-subsystem-net-devices-%i.device") && unit.contains("WantedBy=sys-subsystem-net-devices-%i.device"));
        assert!(unit.contains("ExecStart=/usr/sbin/hostapd /etc/lignite/hostapd/%I.conf"));
        assert_eq!(super::unit("wlan1"), "lignite-ap@wlan1.service");
        assert_eq!(conf_path("wlan1"), "/etc/lignite/hostapd/wlan1.conf");
    }
}
