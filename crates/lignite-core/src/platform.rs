//! What differs between the systems Lignite runs on.
//!
//! Lignite drives the system's own packages, and those are not named or laid
//! out alike everywhere: Debian's Samba server is `smbd.service` and Arch's is
//! `smb.service`; Debian's Tor runs as `debian-tor` and Arch's as `tor`;
//! Debian's dnsmasq and Unbound read a directory of extra settings and Arch's
//! read one file. Everything of that kind is answered here, in one place, so
//! the generators and the apply steps ask instead of assuming.
//!
//! Two families are known: Debian's (Debian itself and Raspberry Pi OS, with
//! apt) and Arch's (with pacman). A system Lignite does not recognise is
//! treated as Debian's family, as it always was.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    #[default]
    Debian,
    Arch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Platform {
    /// `debian`, `raspberry-pi-os`, `arch`, or `other`.
    pub os: String,
    /// `x86-64`, `arm64`, `arm`, or the kernel's own name for anything else.
    pub arch: String,
    pub family: Family,
}

impl Default for Platform {
    fn default() -> Self {
        Self::debian()
    }
}

/// A service Lignite starts, stops or reloads, by what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// The SMB file server.
    Smb,
    /// Its NetBIOS name service, which Lignite keeps off.
    Nmb,
    /// The SSH server.
    Ssh,
    Tor,
    /// What announces file shares to Windows Explorer (WS-Discovery).
    WsDiscovery,
}

impl Platform {
    /// Debian on a PC: what Lignite is built and tested on.
    pub fn debian() -> Self {
        Self { os: "debian".into(), arch: "x86-64".into(), family: Family::Debian }
    }

    pub fn arch_linux() -> Self {
        Self { os: "arch".into(), arch: "x86-64".into(), family: Family::Arch }
    }

    /// From what was found on the machine: its system, its architecture, and
    /// its package manager (`apt`, `pacman`, or none Lignite can drive).
    pub fn found(os: &str, arch: &str, packager: Option<&str>) -> Self {
        let family = if os == "arch" || packager == Some("pacman") { Family::Arch } else { Family::Debian };
        Self { os: os.into(), arch: arch.into(), family }
    }

    pub fn is_arch(&self) -> bool {
        self.family == Family::Arch
    }

    /// The system's name for a service.
    pub fn unit(&self, unit: Unit) -> &'static str {
        match (unit, self.family) {
            (Unit::Smb, Family::Debian) => "smbd.service",
            (Unit::Smb, Family::Arch) => "smb.service",
            (Unit::Nmb, Family::Debian) => "nmbd.service",
            (Unit::Nmb, Family::Arch) => "nmb.service",
            (Unit::Ssh, Family::Debian) => "ssh.service",
            (Unit::Ssh, Family::Arch) => "sshd.service",
            (Unit::Tor, Family::Debian) => "tor@default.service",
            (Unit::Tor, Family::Arch) => "tor.service",
            (Unit::WsDiscovery, Family::Debian) => "wsdd2.service",
            (Unit::WsDiscovery, Family::Arch) => "wsdd.service",
        }
    }

    /// The program that announces file shares to Windows Explorer.
    pub fn ws_discovery_program(&self) -> &'static str {
        match self.family {
            Family::Debian => "wsdd2",
            Family::Arch => "wsdd",
        }
    }

    /// The account the system's Tor package runs Tor as.
    pub fn tor_account(&self) -> &'static str {
        match self.family {
            Family::Debian => "debian-tor",
            Family::Arch => "tor",
        }
    }

    /// Where ddclient reads its settings.
    pub fn ddclient_conf(&self) -> &'static str {
        match self.family {
            Family::Debian => "/etc/ddclient.conf",
            Family::Arch => "/etc/ddclient/ddclient.conf",
        }
    }

    /// The package that brings what Debian's package of this name brings.
    /// `None`: the system's own repositories have nothing for it, so the
    /// feature that needs it works only if the administrator installs the
    /// program some other way.
    pub fn package(&self, debian_name: &str) -> Option<&'static str> {
        if self.family == Family::Debian {
            return Some(leak(debian_name));
        }
        Some(match debian_name {
            "suricata" | "suricata-update" => return None,
            "avahi-daemon" => "avahi",
            "wsdd2" => "wsdd",
            "cryptsetup-bin" => "cryptsetup",
            "conntrack" => "conntrack-tools",
            "ieee-data" => "hwdata",
            "dns-root-data" => "dnssec-anchors",
            "openssh-server" => "openssh",
            // The switch for radios comes with the system's basic tools.
            "rfkill" => "util-linux",
            other => leak(other),
        })
    }

    /// The command that installs packages without asking anything, as
    /// program and arguments, and the one that refreshes the package lists
    /// first when an install fails for want of them.
    pub fn install_command(&self, packages: &[&str]) -> (&'static str, Vec<String>) {
        let mut args: Vec<String> = match self.family {
            Family::Debian => ["DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "-q", "--no-install-recommends"].iter().map(|s| s.to_string()).collect(),
            // `--needed`: what is there already is left alone.
            Family::Arch => ["pacman", "-S", "--needed", "--noconfirm", "--noprogressbar"].iter().map(|s| s.to_string()).collect(),
        };
        args.extend(packages.iter().map(|p| p.to_string()));
        match self.family {
            Family::Debian => ("env", args),
            Family::Arch => ("pacman", args.split_off(1)),
        }
    }

    /// What the administrator would type to install packages by hand.
    pub fn install_hint(&self, packages: &[&str]) -> String {
        match self.family {
            Family::Debian => format!("apt-get install {}", packages.join(" ")),
            Family::Arch => format!("pacman -S {}", packages.join(" ")),
        }
    }

    /// Whether installing after only refreshing the package lists is safe.
    /// On Arch it is not: new lists with old packages is a half-updated
    /// system, so there a failed install is reported instead of retried.
    pub fn may_refresh_lists(&self) -> bool {
        self.family == Family::Debian
    }

    /// The system in a word, for messages: where packages come from.
    pub fn source_name(&self) -> &'static str {
        match (self.family, self.os.as_str()) {
            (Family::Arch, _) => "Arch's repositories",
            (_, "raspberry-pi-os") => "Raspberry Pi OS",
            _ => "Debian",
        }
    }
}

/// Package names are a small fixed set, asked for again and again; keeping
/// each one for the life of the program lets every answer be a plain `&str`.
fn leak(name: &str) -> &'static str {
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap();
    match names.get(name) {
        Some(known) => known,
        None => {
            let kept: &'static str = Box::leak(name.to_string().into_boxed_str());
            names.insert(kept);
            kept
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_family_has_its_own_names() {
        let (debian, arch) = (Platform::debian(), Platform::arch_linux());
        assert_eq!(Platform::default(), debian);
        assert_eq!((debian.unit(Unit::Smb), arch.unit(Unit::Smb)), ("smbd.service", "smb.service"));
        assert_eq!((debian.unit(Unit::Nmb), arch.unit(Unit::Nmb)), ("nmbd.service", "nmb.service"));
        assert_eq!((debian.unit(Unit::Ssh), arch.unit(Unit::Ssh)), ("ssh.service", "sshd.service"));
        assert_eq!((debian.unit(Unit::Tor), arch.unit(Unit::Tor)), ("tor@default.service", "tor.service"));
        assert_eq!((debian.unit(Unit::WsDiscovery), arch.unit(Unit::WsDiscovery)), ("wsdd2.service", "wsdd.service"));
        assert_eq!((debian.tor_account(), arch.tor_account()), ("debian-tor", "tor"));
        assert_eq!((debian.ddclient_conf(), arch.ddclient_conf()), ("/etc/ddclient.conf", "/etc/ddclient/ddclient.conf"));
    }

    #[test]
    fn which_family_a_machine_belongs_to() {
        assert_eq!(Platform::found("debian", "x86-64", Some("apt")).family, Family::Debian);
        let pi = Platform::found("raspberry-pi-os", "arm64", Some("apt"));
        assert_eq!((pi.family, pi.arch.as_str(), pi.source_name()), (Family::Debian, "arm64", "Raspberry Pi OS"));
        assert_eq!(Platform::found("arch", "x86-64", Some("pacman")).family, Family::Arch);
        // A relative of Arch that Lignite does not recognise still gets pacman's ways; anything else, Debian's.
        assert_eq!(Platform::found("other", "x86-64", Some("pacman")).family, Family::Arch);
        assert_eq!(Platform::found("other", "riscv64", None).family, Family::Debian);
        assert!(Platform::arch_linux().is_arch() && !Platform::debian().is_arch());
    }

    #[test]
    fn packages_by_their_name_on_each_system() {
        let (debian, arch) = (Platform::debian(), Platform::arch_linux());
        for name in ["dnsmasq", "suricata", "wsdd2", "ieee-data", "avahi-daemon"] {
            assert_eq!(debian.package(name), Some(name));
        }
        assert_eq!(arch.package("dnsmasq"), Some("dnsmasq"));
        assert_eq!(arch.package("avahi-daemon"), Some("avahi"));
        assert_eq!(arch.package("wsdd2"), Some("wsdd"));
        assert_eq!(arch.package("cryptsetup-bin"), Some("cryptsetup"));
        assert_eq!(arch.package("conntrack"), Some("conntrack-tools"));
        assert_eq!(arch.package("ieee-data"), Some("hwdata"));
        assert_eq!(arch.package("dns-root-data"), Some("dnssec-anchors"));
        // Arch's own repositories have no Suricata.
        assert_eq!((arch.package("suricata"), arch.package("suricata-update")), (None, None));
        // Asked twice, the same name is the same string, not a second copy.
        assert!(std::ptr::eq(arch.package("minidlna").unwrap(), arch.package("minidlna").unwrap()));
    }

    #[test]
    fn installing_without_being_asked_anything() {
        let (program, args) = Platform::debian().install_command(&["tor", "rclone"]);
        assert_eq!((program, args.join(" ")), ("env", "DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends tor rclone".to_string()));
        let (program, args) = Platform::arch_linux().install_command(&["tor"]);
        assert_eq!((program, args.join(" ")), ("pacman", "-S --needed --noconfirm --noprogressbar tor".to_string()));
        assert_eq!(Platform::debian().install_hint(&["tor"]), "apt-get install tor");
        assert_eq!(Platform::arch_linux().install_hint(&["tor", "rclone"]), "pacman -S tor rclone");
        assert!(Platform::debian().may_refresh_lists() && !Platform::arch_linux().may_refresh_lists());
        assert_eq!((Platform::debian().source_name(), Platform::arch_linux().source_name()), ("Debian", "Arch's repositories"));
    }
}
