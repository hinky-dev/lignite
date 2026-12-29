//! Dynamic DNS: the passwords and tokens, the file `ddclient` reads, and what
//! it last published.
//!
//! The configuration names accounts; what signs in to them is kept apart, in
//! root-only files under `/etc/lignite/secrets/ddns`, and is never returned
//! by the API, shown in previews, or included in configuration exports. This
//! module is the only code that reads them.

use crate::sys::{now, Sys};
use anyhow::{bail, Result};
use lignite_core::config::Config;
use lignite_core::ddns::{ddclient_conf, host_for, valid_secret, DDCLIENT_CACHE, DDCLIENT_UNIT};
#[cfg(test)]
use lignite_core::ddns::DDCLIENT_CONF;
use lignite_core::net::valid_id;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const PROGRAM: &str = "ddclient";
pub const PACKAGE: &str = "ddclient";
const SECRETS_DIR: &str = "/etc/lignite/secrets/ddns";
/// A stored secret that no account in the configuration names is removed
/// once it is this old. Not sooner: it may belong to an account that is in
/// the console's draft and has not been applied yet.
const ORPHAN_SECS: u64 = 86_400;

#[derive(Serialize, Deserialize)]
struct Secret {
    password: String,
}

fn secret_path(id: &str) -> String {
    format!("{SECRETS_DIR}/{id}.json")
}

pub fn set_secret(sys: &Sys, id: &str, password: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("not a valid account id");
    }
    if !valid_secret(password) {
        bail!("the password or token is empty, longer than 256 characters, or contains a space, a quote (') or a backslash, which the updater cannot be given. Services usually offer a token or an update key to use instead of your account password");
    }
    sys.mkdir("/etc/lignite/secrets", 0o700)?;
    sys.mkdir(SECRETS_DIR, 0o700)?;
    sys.write(&secret_path(id), &serde_json::to_string(&Secret { password: password.into() })?, 0o600)?;
    Ok(())
}

pub fn remove_secret(sys: &Sys, id: &str) -> Result<bool> {
    if !valid_id(id) {
        bail!("not a valid account id");
    }
    Ok(sys.remove(&secret_path(id))?)
}

fn secret(sys: &Sys, id: &str) -> Option<String> {
    serde_json::from_str::<Secret>(&sys.read(&secret_path(id))?).ok().map(|s| s.password)
}

pub fn has_secret(sys: &Sys, id: &str) -> bool {
    valid_id(id) && secret(sys, id).is_some()
}

/// Writes ddclient's settings for every account that has a password or token
/// stored. Returns whether the file changed, and the accounts left out.
pub fn write_conf(sys: &Sys, cfg: &Config, path: &str) -> Result<(bool, Vec<String>)> {
    let (text, missing) = ddclient_conf(cfg, &|id| secret(sys, id));
    Ok((sys.write(path, &text, 0o600)?, missing))
}

/// Removes stored secrets that belong to no account any more.
pub fn forget_orphans(sys: &Sys, cfg: &Config) -> Vec<String> {
    let mut removed = vec![];
    for name in sys.list(SECRETS_DIR) {
        let Some(id) = name.strip_suffix(".json") else { continue };
        if cfg.ddns.entries.iter().any(|e| e.id == id) {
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

/// What ddclient last did for one name.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    /// The name as the configuration has it.
    pub host: String,
    pub entry: String,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    /// `good`, `failed`, `noconnect`, or the service's own error word.
    pub result: Option<String>,
    /// When the service last accepted an update.
    pub updated: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub installed: bool,
    pub active: bool,
    /// The port whose address is published.
    pub interface: Option<String>,
    /// Account ids that have a password or token stored.
    pub stored: Vec<String>,
    pub hosts: Vec<HostStatus>,
}

/// ddclient's cache: after two `##` header lines, one line a name,
/// `key=value,key=value,... name`.
pub fn parse_cache(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut hosts = HashMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (options, host) = line.rsplit_once(' ').unwrap_or(("", line));
        let fields = options.split(',').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
        hosts.insert(host.to_ascii_lowercase(), fields);
    }
    hosts
}

pub fn host_statuses(cfg: &Config, cache: &str) -> Vec<HostStatus> {
    let cached = parse_cache(cache);
    let mut out = vec![];
    for e in &cfg.ddns.entries {
        for host in &e.hostnames {
            let fields = cached.get(&host_for(e.provider, host));
            let get = |keys: &[&str]| keys.iter().find_map(|k| fields?.get(*k).filter(|v| !v.is_empty()).cloned());
            out.push(HostStatus {
                host: host.clone(),
                entry: e.id.clone(),
                ipv4: get(&["ipv4", "ip"]).filter(|v| v.parse::<std::net::Ipv4Addr>().is_ok()),
                ipv6: get(&["ipv6"]).filter(|v| v.parse::<std::net::Ipv6Addr>().is_ok()),
                result: get(&["status-ipv4", "status", "status-ipv6"]),
                updated: get(&["mtime"]).and_then(|v| v.parse().ok()).filter(|t| *t > 0),
            });
        }
    }
    out
}

pub fn status(sys: &Sys, cfg: &Config, demo: bool) -> Status {
    let interface = lignite_core::ddns::wan_interface(cfg);
    if demo {
        let hosts = cfg.ddns.entries.iter().flat_map(|e| e.hostnames.iter().map(move |h| HostStatus { host: h.clone(), entry: e.id.clone(), ipv4: Some("203.0.113.24".into()), ipv6: e.ipv6.then(|| "2001:db8:24::1".into()), result: Some("good".into()), updated: Some(now().saturating_sub(5400)) })).collect();
        return Status { installed: true, active: cfg.ddns.enabled, interface, stored: cfg.ddns.entries.iter().map(|e| e.id.clone()).collect(), hosts };
    }
    Status {
        installed: sys.has(PROGRAM),
        active: sys.exec && sys.run("systemctl", &["is-active", "--quiet", DDCLIENT_UNIT]).ok,
        interface,
        stored: cfg.ddns.entries.iter().filter(|e| has_secret(sys, &e.id)).map(|e| e.id.clone()).collect(),
        hosts: host_statuses(cfg, &sys.read(DDCLIENT_CACHE).unwrap_or_default()),
    }
}

/// Brings a change of stored secret into effect when dynamic DNS is already
/// running: rewrite ddclient's settings and restart it, which makes it check
/// every name straight away. Returns whether it was restarted.
pub fn refresh(sys: &Sys, cfg: &Config) -> bool {
    if !cfg.ddns.enabled || !sys.has(PROGRAM) {
        return false;
    }
    let Ok((_, missing)) = write_conf(sys, cfg, crate::plugins::platform(sys).ddclient_conf()) else { return false };
    if missing.len() == cfg.ddns.entries.len() {
        let _ = sys.run("systemctl", &["disable", "--quiet", "--now", DDCLIENT_UNIT]);
        return false;
    }
    let _ = sys.run("systemctl", &["enable", "--quiet", DDCLIENT_UNIT]);
    let out = sys.run("systemctl", &["restart", DDCLIENT_UNIT]);
    out.ok && !out.skipped
}

#[cfg(test)]
mod tests {
    use super::*;
    use lignite_core::config::{DdnsEntry, DdnsProvider};

    fn scratch(name: &str) -> (Sys, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lignite-ddns-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Sys { root: dir.clone(), exec: false }, dir)
    }

    fn config() -> Config {
        let mut c = Config::starter("wan0", "lan0", "192.168.11.1/24");
        c.ddns.enabled = true;
        c.ddns.entries = vec![
            DdnsEntry { id: "duck".into(), provider: DdnsProvider::Duckdns, hostnames: vec!["myhouse.duckdns.org".into()], zone: String::new(), login: String::new(), server: String::new(), ipv6: true },
            DdnsEntry { id: "cf".into(), provider: DdnsProvider::Cloudflare, hostnames: vec!["home.example.com".into(), "vpn.example.com".into()], zone: "example.com".into(), login: String::new(), server: String::new(), ipv6: false },
        ];
        c
    }

    #[test]
    fn secrets_are_kept_apart_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let (sys, dir) = scratch("secrets");
        let cfg = config();
        assert!(!has_secret(&sys, "duck"));
        let (_, missing) = write_conf(&sys, &cfg, DDCLIENT_CONF).unwrap();
        assert_eq!(missing, ["duck", "cf"]);

        set_secret(&sys, "duck", "0a1b2c3d-token").unwrap();
        assert!(has_secret(&sys, "duck") && !has_secret(&sys, "cf"));
        let mode = |p: &str| std::fs::metadata(sys.path(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode("/etc/lignite/secrets/ddns/duck.json"), 0o600);
        assert_eq!(mode("/etc/lignite/secrets/ddns"), 0o700);
        let (changed, missing) = write_conf(&sys, &cfg, DDCLIENT_CONF).unwrap();
        assert!(changed);
        assert_eq!(missing, ["cf"]);
        let conf = sys.read(DDCLIENT_CONF).unwrap();
        assert!(conf.contains("password='0a1b2c3d-token' myhouse\n") && conf.contains("usev4=ifv4, ifv4=wan0") && !conf.contains("example.com"), "{conf}");
        assert_eq!(mode(DDCLIENT_CONF), 0o600, "the file holds the token");

        // What cannot be written between quotes is refused before it is stored.
        for bad in ["", "it's", "two words", "back\\slash", "line\nprotocol=x"] {
            assert!(set_secret(&sys, "cf", bad).is_err(), "{bad:?}");
        }
        assert!(set_secret(&sys, "../../etc/passwd", "hunter22").is_err() && remove_secret(&sys, "../x").is_err());
        assert!(!has_secret(&sys, "cf"));

        // A secret nobody names is kept while it is fresh, in case its account is only in a draft.
        set_secret(&sys, "draft", "hunter22").unwrap();
        assert_eq!(forget_orphans(&sys, &cfg), Vec::<String>::new());
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        std::fs::File::options().write(true).open(sys.path("/etc/lignite/secrets/ddns/draft.json")).unwrap().set_modified(old).unwrap();
        std::fs::File::options().write(true).open(sys.path("/etc/lignite/secrets/ddns/duck.json")).unwrap().set_modified(old).unwrap();
        assert_eq!(forget_orphans(&sys, &cfg), ["draft"], "and removed once it is old; a named one never is");
        assert!(has_secret(&sys, "duck"));

        assert!(remove_secret(&sys, "duck").unwrap() && !remove_secret(&sys, "duck").unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_what_ddclient_last_published() {
        let cache = "## ddclient-3.11.2\n## last updated at Fri Dec 25 12:00:00 2026 (1798200000)\natime=0,ipv4=203.0.113.24,ipv6=2001:db8:24::1,mtime=1798199000,status-ipv4=good,status-ipv6=good,wtime=30 myhouse\natime=0,backupmx=0,ip=203.0.113.24,mtime=1798198000,status=good,wtime=30 home.example.com\natime=1798199500,mtime=0,status-ipv4=failed,warned-min-error-interval=0,wtime=30 vpn.example.com\nsomething.else.example\n";
        let hosts = host_statuses(&config(), cache);
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0], HostStatus { host: "myhouse.duckdns.org".into(), entry: "duck".into(), ipv4: Some("203.0.113.24".into()), ipv6: Some("2001:db8:24::1".into()), result: Some("good".into()), updated: Some(1798199000) }, "found under the bare name DuckDNS uses");
        assert_eq!((hosts[1].ipv4.as_deref(), hosts[1].result.as_deref(), hosts[1].updated), (Some("203.0.113.24"), Some("good"), Some(1798198000)), "the older single-address fields");
        assert_eq!((hosts[2].ipv4.as_deref(), hosts[2].result.as_deref(), hosts[2].updated), (None, Some("failed"), None));
        // Nothing published yet, or a file that is not a cache at all.
        assert!(host_statuses(&config(), "").iter().all(|h| h.result.is_none() && h.ipv4.is_none()));
        assert!(host_statuses(&config(), "ip=<script>,status=good myhouse\n")[0].ipv4.is_none(), "only an address is passed on as an address");
    }
}
