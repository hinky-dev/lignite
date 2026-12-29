//! The Tor plugin: sends chosen networks, or everything, through Tor.
//!
//! It ships inside Lignite but is an ordinary plugin: everything it needs
//! from the router it says in an [`Answer`]. It writes Tor's own settings
//! file and asks for Tor's package and service; from the firewall it asks
//! for redirects into Tor's listeners and for everything else to be refused;
//! and it tells the core where DNS lookups go and that IPv6, which Tor does
//! not carry here, stays out.
//!
//! Tor carries TCP and DNS only, so everything else a Tor-routed network
//! sends to the internet is refused rather than leaked.

use super::tor_control;
use crate::sys::Sys;
use lignite_core::config::{Config, Zone, ZoneKind};
use lignite_core::net::Cidr4;
use lignite_core::plugin::{ActionInfo, Answer, Call, Check, Effects, Exempt, FirewallRequest, Heading, Manifest, Nav, Package, PluginFile, PluginService, Proto, Request, Traffic, PROTOCOL};
use lignite_core::{Issue, Severity};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fmt::Write;
use std::path::PathBuf;

pub const ID: &str = "tor";
/// Tor's transparent-proxy listener; redirected TCP connections land here.
const TRANS_PORT: u16 = 9040;
/// Tor's DNS listener.
const DNS_PORT: u16 = 9053;
/// Loopback address where Tor answers DNS on port 53 for the router itself.
const DNS_LOOPBACK: &str = "127.0.0.2";
/// Addresses Tor hands out for names it must map itself (`.onion`).
const VIRTUAL_NET: &str = "10.192.0.0/10";
const TORRC: &str = "/etc/tor/torrc";
/// What Debian's package calls the service and the account it runs as.
const UNIT: &str = "tor@default.service";
const ACCOUNT: &str = "debian-tor";
const PROGRAM: &str = "tor";
const NEW_IDENTITY: &str = "new-identity";

/// Which networks have their traffic sent through Tor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Off,
    /// Only the networks listed in `networks`.
    Networks,
    /// Every local network and VPN tunnel ("whole router").
    All,
}

/// How the router's own traffic (updates, list downloads) leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RouterTraffic {
    Direct,
    Tor,
}

/// `scope: all` together with `routerTraffic: tor` is "paranoid" mode: nothing
/// leaves the router for the internet except through Tor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub scope: Scope,
    /// Zones routed through Tor when `scope` is `networks`.
    pub networks: Vec<String>,
    pub router_traffic: RouterTraffic,
    /// Keep time synchronisation (NTP, which is UDP and cannot use Tor) going
    /// out directly when the router's own traffic uses Tor. Tor stops working
    /// when the clock drifts.
    pub direct_ntp: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { scope: Scope::Off, networks: vec![], router_traffic: RouterTraffic::Direct, direct_ntp: true }
    }
}

impl Settings {
    /// The Tor service is needed at all.
    fn active(&self) -> bool {
        self.scope != Scope::Off || self.router_traffic == RouterTraffic::Tor
    }

    fn router_too(&self) -> bool {
        self.router_traffic == RouterTraffic::Tor
    }

    /// Whole router plus the router's own traffic.
    fn paranoid(&self) -> bool {
        self.scope == Scope::All && self.router_too()
    }

    /// Short name of the current arrangement, for status displays.
    fn mode(&self) -> &'static str {
        match (self.scope, self.router_traffic) {
            (Scope::Off, RouterTraffic::Direct) => "off",
            (Scope::Off, RouterTraffic::Tor) => "router-traffic",
            (Scope::Networks, _) => "networks",
            (Scope::All, RouterTraffic::Direct) => "router",
            (Scope::All, RouterTraffic::Tor) => "paranoid",
        }
    }

    /// Zones whose traffic is sent through Tor.
    fn zones(&self, cfg: &Config) -> Vec<Zone> {
        cfg.zones()
            .into_iter()
            .filter(|z| z.kind != ZoneKind::Wan)
            .filter(|z| match self.scope {
                Scope::Off => false,
                Scope::Networks => self.networks.contains(&z.name),
                Scope::All => true,
            })
            .collect()
    }
}

pub fn manifest() -> Manifest {
    Manifest {
        id: ID.into(),
        name: "Tor".into(),
        summary: "Send chosen networks, or everything, through the Tor network.".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: PROTOCOL,
        program: None,
        nav: Nav { label: "Tor".into(), icon: "venetian-mask".into(), parent: None, after: Some("portal".into()) },
        heading: Heading { title: "Out of sight.".into(), tagline: "Send chosen networks, or everything, through the Tor network.".into() },
        settings: serde_json::to_value(Settings::default()).expect("settings are plain data"),
        zone_lists: vec!["networks".into()],
        status_secs: 5,
        actions: vec![ActionInfo { id: NEW_IDENTITY.into(), label: "New identity".into() }],
    }
}

fn settings_path(rest: &str) -> String {
    format!("plugins.{ID}.settings{}{rest}", if rest.is_empty() { "" } else { "." })
}

fn error(path: String, message: impl Into<String>) -> Issue {
    Issue { severity: Severity::Error, path, message: message.into() }
}

fn warning(path: impl Into<String>, message: impl Into<String>) -> Issue {
    Issue { severity: Severity::Warning, path: path.into(), message: message.into() }
}

pub fn answer(request: &Request) -> Answer {
    let settings: Settings = if request.settings.is_null() {
        Settings::default()
    } else {
        match serde_json::from_value(request.settings.clone()) {
            Ok(s) => s,
            Err(e) if request.call == Call::Plan && request.enabled => return Answer { issues: vec![error(settings_path(""), format!("Tor's settings are not valid: {e}."))], services: vec![service(request, false)], ..Answer::default() },
            Err(_) => Settings::default(),
        }
    };
    match request.call {
        Call::Plan => plan(request, &settings),
        Call::Status => status(request, &settings),
        Call::Action => action(request),
    }
}

/// Tor's unit starts before the core's own services: when the router's own
/// traffic depends on it, nothing else on the router reaches the internet
/// until it is up. It only exists once the package is installed.
fn service(request: &Request, wanted: bool) -> PluginService {
    PluginService { unit: unit(request), wanted, first: true, if_installed: Some(PROGRAM.into()) }
}

/// What this system calls Tor's service, and the account Tor runs as. Debian's unless told otherwise.
fn unit(request: &Request) -> String {
    request.facts.units.get("tor").cloned().unwrap_or_else(|| UNIT.into())
}

fn account(request: &Request) -> String {
    request.facts.accounts.get("tor").cloned().unwrap_or_else(|| ACCOUNT.into())
}

/// How Tor is asked whether it accepts the file, before anything is changed.
/// The check runs as root with a scratch data directory. Where the file names
/// the account Tor runs as (Arch), Tor would change to that account even to
/// check, and then be unable to use the scratch directory; so the check alone
/// is told to stay root.
fn verify_args(arch: bool) -> Vec<String> {
    let mut args: Vec<String> = ["--verify-config", "--hush", "-f", "{file}", "--DataDirectory", "{dir}/tor-data"].map(String::from).to_vec();
    if arch {
        args.extend(["--User", "root"].map(String::from));
    }
    args
}

/// Arch's package leaves to the settings file what Debian's unit supplies.
fn arch(request: &Request) -> bool {
    request.facts.family == "arch"
}

fn plan(request: &Request, s: &Settings) -> Answer {
    if !request.enabled {
        return Answer { services: vec![service(request, false)], ..Answer::default() };
    }
    let cfg = &request.config;
    let zones = cfg.zones();
    let mut issues = vec![];
    for (i, z) in s.networks.iter().enumerate() {
        match zones.iter().find(|x| &x.name == z) {
            None => issues.push(error(settings_path(&format!("networks[{i}]")), format!("Unknown network {z}."))),
            Some(x) if x.kind == ZoneKind::Wan => issues.push(error(settings_path(&format!("networks[{i}]")), "An upstream (WAN) network cannot be routed through Tor; choose local networks.")),
            _ => {}
        }
    }
    if s.scope == Scope::Networks && s.networks.is_empty() {
        issues.push(error(settings_path("networks"), "Choose at least one network to route through Tor, or pick another scope."));
    }
    if !s.active() {
        return Answer { issues, services: vec![service(request, false)], ..Answer::default() };
    }
    if !zones.iter().any(|z| z.kind == ZoneKind::Wan) {
        issues.push(error(settings_path(""), "Tor needs an upstream (WAN) network to reach the internet through."));
    }
    // Tor answers names it must map itself (.onion) with addresses from this
    // range; a real network there would be shadowed.
    let virt = Cidr4::parse(VIRTUAL_NET).expect("constant is valid");
    for z in zones.iter().filter(|z| z.cidr.is_some_and(|c| c.overlaps(&virt))) {
        issues.push(error(settings_path(""), format!("Network {} overlaps {VIRTUAL_NET}, which Tor uses for .onion addresses. Move that network to another range.", z.name)));
    }
    if s.router_too() && !s.direct_ntp {
        issues.push(warning(settings_path("directNtp"), "With time synchronisation blocked the clock will drift, and Tor stops working once it is off by more than a few minutes."));
    }
    if s.router_too() {
        issues.push(warning(settings_path("routerTraffic"), "The router's own downloads (updates, blocklists, detection rules) will go through Tor and be slow. If Tor cannot connect, they fail."));
    }
    let routed = s.zones(cfg);
    let names: Vec<String> = routed.iter().map(|z| z.name.clone()).collect();
    if !routed.is_empty() {
        issues.push(warning(settings_path("scope"), format!("On {}: only TCP and DNS reach the internet, through Tor. Calls, most games and other UDP traffic will not work there.", names.join(", "))));
    }
    if cfg.ids.enabled && !routed.is_empty() {
        issues.push(warning("ids", "Traffic sent through Tor is not inspected by intrusion detection on its way out."));
    }
    // What other features should know about the router's own traffic going through Tor.
    if s.router_too() {
        if cfg.ddns.enabled {
            issues.push(warning("ddns.enabled", "Dynamic DNS publishes this router's real address under a name, and its updates leave through Tor like the rest of the router's own traffic. That may not be what sending the router's traffic through Tor was for."));
        }
        for (i, _) in cfg.samba.shares.iter().enumerate().filter(|(_, share)| share.s3.is_some()) {
            issues.push(warning(format!("samba.shares[{i}].s3"), "The router's own traffic goes through Tor, so transfers to and from this bucket will be very slow."));
        }
    }

    let all = s.scope == Scope::All;
    let mut firewall = vec![];
    if !names.is_empty() {
        firewall.push(if all {
            // dnsmasq answers (blocking, local names) and asks Tor itself, so
            // DNS aimed at any other resolver is brought back to the router.
            FirewallRequest::Redirect { zones: names.clone(), traffic: Traffic::DnsElsewhere, port: 53, comment: "tor: dns stays on the router".into() }
        } else {
            // The router's resolver also serves networks that are not behind
            // Tor, so these networks' DNS goes to Tor's own resolver instead.
            FirewallRequest::Redirect { zones: names.clone(), traffic: Traffic::Dns, port: DNS_PORT, comment: "tor: dns".into() }
        });
        firewall.push(FirewallRequest::Redirect { zones: names.clone(), traffic: Traffic::TcpTo { net: VIRTUAL_NET.into() }, port: TRANS_PORT, comment: "tor: onion addresses".into() });
        firewall.push(FirewallRequest::Redirect { zones: names.clone(), traffic: Traffic::InternetTcp, port: TRANS_PORT, comment: "tor: all tcp".into() });
        // Redirected connections arrive on these ports.
        firewall.push(FirewallRequest::Open { zones: names.clone(), port: TRANS_PORT, protocol: Proto::Tcp, label: "tor".into() });
        if !all {
            firewall.push(FirewallRequest::Open { zones: names.clone(), port: DNS_PORT, protocol: Proto::Both, label: "tor dns".into() });
        }
        firewall.push(FirewallRequest::NoDirectInternet { zones: names.clone(), comment: "tor: only tcp and dns leave, through tor".into() });
    }
    if s.router_too() {
        // Only Tor itself (and the resolver, while networks outside Tor
        // still need it) may open connections towards the internet.
        let mut exempt = vec![Exempt { account: account(request), comment: "tor's own connections".into() }];
        if !all {
            let resolver = request.facts.accounts.get("resolver").cloned().unwrap_or_else(|| "unbound".into());
            exempt.push(Exempt { account: resolver, comment: "resolver for networks outside tor".into() });
        }
        firewall.push(FirewallRequest::LockRouterEgress {
            port: TRANS_PORT,
            exempt,
            ntp: s.direct_ntp.then(|| "time sync, which tor needs and cannot carry".to_string()),
            redirect_comment: "tor: router's own connections".into(),
            comment: "tor: nothing else leaves directly".into(),
        });
    }

    let effects = Effects {
        // With every network behind Tor, dnsmasq asks Tor and nothing may resolve directly.
        dns_upstream: all.then_some(DNS_PORT),
        router_resolver: s.router_too().then(|| DNS_LOOPBACK.to_string()),
        // Tor carries no IPv6 here, so it would be a way around Tor.
        ipv6_off: (all || s.router_too()).then(|| "IPv6 stays off while everything, or the router's own traffic, goes through Tor: Tor carries no IPv6 here, so it would be a way around it.".to_string()),
        no_ipv6_zones: names,
    };
    Answer {
        issues,
        effects,
        firewall,
        files: vec![PluginFile { path: TORRC.into(), content: torrc(cfg, s, arch(request)), mode: 0o644 }],
        services: vec![service(request, true)],
        // The firewall names Tor's account, so the package has to be there
        // before the ruleset is even checked.
        packages: vec![Package { program: PROGRAM.into(), packages: vec!["tor".into()] }],
        checks: vec![Check { program: PROGRAM.into(), file: TORRC.into(), args: verify_args(arch(request)) }],
        ..Answer::default()
    }
}

/// Debian's unit supplies the account, data directory and control socket; this
/// file only turns the daemon into a transparent proxy. Arch's unit supplies
/// none of them, so there the file names them too. The control socket goes in
/// Tor's own directory, the one place Arch's unit lets Tor write.
///
/// The listeners bind loopback and the router's address on each Tor-routed
/// network, never every address: a redirected connection arrives on the
/// address of the interface it came in on, and binding only those means the
/// proxy is not reachable from the internet even if the firewall were absent.
fn torrc(cfg: &Config, s: &Settings, arch: bool) -> String {
    let mut t = format!("# Generated by Lignite. Do not edit: changes are overwritten on the next apply.\nSocksPort 0\nVirtualAddrNetworkIPv4 {VIRTUAL_NET}\nAutomapHostsOnResolve 1\n");
    let _ = writeln!(t, "TransPort 127.0.0.1:{TRANS_PORT}");
    let _ = writeln!(t, "DNSPort 127.0.0.1:{DNS_PORT}");
    let per_network_dns = s.scope == Scope::Networks;
    for z in s.zones(cfg) {
        let Some(c) = z.cidr else { continue };
        let _ = writeln!(t, "TransPort {}:{TRANS_PORT}", c.addr);
        if per_network_dns {
            let _ = writeln!(t, "DNSPort {}:{DNS_PORT}", c.addr);
        }
    }
    if s.router_too() {
        let _ = writeln!(t, "DNSPort {DNS_LOOPBACK}:53");
    }
    if arch {
        let _ = writeln!(t, "User tor\nDataDirectory /var/lib/tor\nLog notice syslog\nControlSocket {}\nCookieAuthentication 1\nCookieAuthFile {}", tor_control::ARCH.0, tor_control::ARCH.1);
    }
    t
}

fn sys_for(request: &Request) -> Sys {
    Sys::new(request.facts.root.as_ref().map(PathBuf::from), true)
}

/// What the applied settings ask for, next to what Tor itself reports.
fn status(request: &Request, s: &Settings) -> Answer {
    let live = if request.facts.demo && request.enabled && s.active() {
        tor_control::Status { running: true, bootstrap: 100, summary: "Done (demo)".into(), circuit_established: true, version: Some("demo".into()) }
    } else {
        tor_control::status(&sys_for(request), arch(request))
    };
    let mut status = serde_json::to_value(live).unwrap_or_default();
    let on = request.enabled;
    status["mode"] = json!(if on { s.mode() } else { "off" });
    status["paranoid"] = json!(on && s.paranoid());
    status["networks"] = json!(if on { s.zones(&request.config).into_iter().map(|z| z.name).collect::<Vec<_>>() } else { vec![] });
    Answer { status, ..Answer::default() }
}

fn action(request: &Request) -> Answer {
    if request.action != NEW_IDENTITY {
        return Answer { error: Some(format!("Tor has no action named {}.", request.action)), ..Answer::default() };
    }
    if request.facts.demo {
        return Answer::default();
    }
    match tor_control::new_identity(&sys_for(request), arch(request)) {
        Ok(()) => Answer::default(),
        Err(e) => Answer { error: Some(format!("{e:#}")), ..Answer::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lignite_core::config::PluginState;
    use lignite_core::plugin::{Contributions, Facts};
    use lignite_core::{nft, render, validate, Resolved, Runtime};

    fn with(cfg: &Config, s: &Settings) -> Config {
        let mut c = cfg.clone();
        c.plugins.insert(ID.into(), PluginState { enabled: true, settings: serde_json::to_value(s).unwrap() });
        c
    }

    /// The configuration with Tor's answer for it, the way the router puts them together.
    fn resolved(cfg: &Config) -> Resolved<'_> {
        let state = cfg.plugins.get(ID).cloned().unwrap_or_default();
        let request = Request { protocol: PROTOCOL, call: Call::Plan, enabled: state.enabled, config: cfg.clone(), settings: state.settings, facts: Facts::debian(), action: String::new(), args: serde_json::Value::Null };
        let mut ext = Contributions::default();
        ext.add(cfg, ID, state.enabled, answer(&request));
        assert_eq!(ext.ensure_complete(), Ok(()));
        Resolved { cfg, ext, platform: Default::default() }
    }

    fn rules(cfg: &Config) -> String {
        nft::render(&resolved(cfg), &Runtime::default())
    }

    #[test]
    fn on_arch_tor_goes_by_arch_s_names_and_its_file_says_what_arch_s_unit_does_not() {
        use lignite_core::Platform;
        let cfg = with(&Config::demo(), &Settings { scope: Scope::All, router_traffic: RouterTraffic::Tor, ..Settings::default() });
        let state = cfg.plugins.get(ID).cloned().unwrap();
        let on = |platform: &Platform| {
            let request = Request { protocol: PROTOCOL, call: Call::Plan, enabled: true, config: cfg.clone(), settings: state.settings.clone(), facts: Facts::on(platform), action: String::new(), args: serde_json::Value::Null };
            let plan = answer(&request);
            let mut ext = Contributions::default();
            ext.add(&cfg, ID, true, plan.clone());
            assert_eq!(ext.ensure_complete(), Ok(()));
            (plan, nft::render(&Resolved { cfg: &cfg, ext, platform: platform.clone() }, &Runtime::default()))
        };
        let (debian, debian_rules) = on(&Platform::debian());
        let (arch, arch_rules) = on(&Platform::arch_linux());
        assert_eq!((debian.services[0].unit.as_str(), arch.services[0].unit.as_str()), ("tor@default.service", "tor.service"));
        // The firewall lets Tor's own account out, and that account has another name.
        assert!(debian_rules.contains("meta skuid \"debian-tor\" accept") && !debian_rules.contains("meta skuid \"tor\""));
        assert!(arch_rules.contains("meta skuid \"tor\" accept") && !arch_rules.contains("debian-tor"), "{arch_rules}");
        assert_eq!(debian_rules.replace("debian-tor", "tor"), arch_rules, "nothing else about the rules differs");
        // Debian's unit names the account, the data directory and the control socket; on Arch the file has to.
        let (d, a) = (&debian.files[0].content, &arch.files[0].content);
        assert!(!d.contains("User ") && !d.contains("ControlSocket"));
        for line in ["User tor", "DataDirectory /var/lib/tor", "ControlSocket /var/lib/tor/control", "CookieAuthentication 1", "CookieAuthFile /var/lib/tor/control.authcookie"] {
            assert!(a.lines().any(|l| l == line), "missing {line:?} in:\n{a}");
        }
        assert!(a.starts_with(d.as_str()), "the proxy itself is set up the same way");
        // Checking the file must not make Tor change account, or it could not use the scratch directory.
        assert!(!debian.checks[0].args.iter().any(|a| a == "--User"));
        assert_eq!(arch.checks[0].args[arch.checks[0].args.len() - 2..], ["--User", "root"]);
        // A plugin that is told nothing about the system goes by Debian's names, as before.
        let untold = Request { protocol: PROTOCOL, call: Call::Plan, enabled: true, config: cfg.clone(), settings: state.settings.clone(), facts: Facts::default(), action: String::new(), args: serde_json::Value::Null };
        assert_eq!(answer(&untold).services[0].unit, UNIT);
    }

    fn errors(cfg: &Config) -> Vec<String> {
        validate(&resolved(cfg)).into_iter().filter(|i| i.severity == Severity::Error).map(|i| format!("{}: {}", i.path, i.message)).collect()
    }

    fn networks(names: &[&str]) -> Settings {
        Settings { scope: Scope::Networks, networks: names.iter().map(|n| n.to_string()).collect(), ..Settings::default() }
    }

    #[test]
    fn rules_by_mode() {
        let demo = Config::demo();
        for off in [rules(&demo), rules(&with(&demo, &Settings::default()))] {
            assert!(!off.contains("tor") && !off.contains("output"), "no trace of Tor when it is off");
        }

        // Selected network.
        let t = rules(&with(&demo, &networks(&["Guest"])));
        assert!(t.contains("iifname { \"enp1s0f1.20\" } meta nfproto ipv4 meta l4proto { tcp, udp } th dport 53 redirect to :9053"));
        assert!(t.contains("iifname { \"enp1s0f1.20\" } ip daddr 10.192.0.0/10 meta l4proto tcp redirect to :9040"));
        assert!(t.contains("ip daddr != { 192.168.10.0/24, 192.168.20.0/24, 192.168.30.0/24 } meta l4proto tcp redirect to :9040"));
        assert!(t.contains("iifname \"enp1s0f1.20\" tcp dport 9040 accept"));
        assert!(t.contains("iifname { \"enp1s0f1.20\" } ip daddr != { 192.168.10.0/24, 192.168.20.0/24, 192.168.30.0/24 } reject"));
        assert!(!t.contains("iifname \"enp1s0f1\" tcp dport 9040"), "networks outside Tor cannot reach its listener");
        assert!(!t.contains("chain output"), "the router's own traffic is untouched");
        // The kill switch sits before the user's rules.
        assert!(t.find("only tcp and dns leave").unwrap() < t.find("rule:01").unwrap());

        // Whole router, router direct.
        let mut s = Settings { scope: Scope::All, ..Settings::default() };
        let t = rules(&with(&demo, &s));
        assert!(t.contains("iifname { \"enp1s0f1\", \"enp1s0f1.20\", \"enp1s0f1.30\" } meta nfproto ipv4 fib daddr type != local meta l4proto { tcp, udp } th dport 53 redirect to :53"));
        assert!(!t.contains("redirect to :9053") && !t.contains("chain output"));

        // Paranoid.
        s.router_traffic = RouterTraffic::Tor;
        let t = rules(&with(&demo, &s));
        assert!(t.contains("chain output_nat") && t.contains("oifname != { \"enp1s0f0\" } accept"));
        assert!(t.contains("priority filter; policy accept;\n\t\tfib daddr type local accept"), "redirected connections must pass the output filter");
        assert!(t.contains("meta skuid \"debian-tor\" accept"));
        assert!(!t.contains("skuid \"unbound\""), "nothing resolves directly in paranoid mode");
        assert!(t.contains("udp dport 123 accept") && t.contains("nothing else leaves directly"));
        s.direct_ntp = false;
        assert!(!rules(&with(&demo, &s)).contains("dport 123"));

        // Router's own traffic through Tor while some networks stay direct:
        // Unbound still has to reach the internet for them.
        let s = Settings { router_traffic: RouterTraffic::Tor, ..networks(&["Guest"]) };
        assert!(rules(&with(&demo, &s)).contains("meta skuid \"unbound\" accept"));

        // A portal network behind Tor: only signed-in guests reach Tor.
        let mut c = with(&demo, &s);
        c.portal.enabled = true;
        c.portal.networks = vec!["Guest".into()];
        let t = rules(&c);
        assert!(t.contains("iifname \"enp1s0f1.20\" ip saddr @portal_auth tcp dport 9040 accept"));
        assert!(t.find("captive portal").unwrap() < t.find("tor: all tcp").unwrap());

        // Switched off, whatever the settings say: no trace, and the service is stopped.
        c.plugins.get_mut(ID).unwrap().enabled = false;
        let r = resolved(&c);
        assert!(!nft::render(&r, &Runtime::default()).contains("tor"));
        assert_eq!(r.ext.services.iter().map(|(_, s)| (s.unit.as_str(), s.wanted)).collect::<Vec<_>>(), [(UNIT, false)]);
        assert!(r.ext.files.is_empty() && r.ext.packages.is_empty());
    }

    #[test]
    fn dns_files_and_services() {
        let get = |files: &[render::RenderedFile], path: &str| files.iter().find(|f| f.path == path).map(|f| f.content.clone()).unwrap_or_else(|| panic!("{path} not rendered"));
        let unbound = |r: &Resolved| render::services(r).into_iter().find(|s| s.unit == "unbound.service").unwrap().wanted;
        let tor_unit = |r: &Resolved| r.ext.services.iter().find(|(_, s)| s.unit == UNIT).map(|(_, s)| (s.wanted, s.first));
        let demo = Config::demo();
        let r = resolved(&demo);
        assert!(!render::render(&r, &Runtime::default()).iter().any(|f| f.path == TORRC) && tor_unit(&r) == Some((false, true)) && unbound(&r));

        // Selected networks: Tor runs, everyone else still resolves through Unbound.
        let c = with(&demo, &networks(&["Guest"]));
        let r = resolved(&c);
        let files = render::render(&r, &Runtime::default());
        assert_eq!(get(&files, TORRC).lines().skip(1).collect::<Vec<_>>(), ["SocksPort 0", "VirtualAddrNetworkIPv4 10.192.0.0/10", "AutomapHostsOnResolve 1", "TransPort 127.0.0.1:9040", "DNSPort 127.0.0.1:9053", "TransPort 192.168.20.1:9040", "DNSPort 192.168.20.1:9053"]);
        assert!(get(&files, render::DNSMASQ_CONF).contains("server=127.0.0.1#5335"));
        assert!(get(&files, render::RESOLV_CONF).contains("nameserver 127.0.0.1\n"));
        assert!(tor_unit(&r) == Some((true, true)) && unbound(&r));
        assert_eq!(r.ext.packages.iter().map(|(_, p)| p.program.as_str()).collect::<Vec<_>>(), ["tor"]);
        assert_eq!(r.ext.checks[0].1.file, TORRC);

        // Paranoid: dnsmasq asks Tor, Unbound is off, the router resolves through Tor.
        let c = with(&demo, &Settings { scope: Scope::All, networks: vec![], router_traffic: RouterTraffic::Tor, direct_ntp: true });
        let r = resolved(&c);
        let files = render::render(&r, &Runtime::default());
        assert!(get(&files, render::DNSMASQ_CONF).contains("server=127.0.0.1#9053") && !get(&files, render::DNSMASQ_CONF).contains("5335"));
        let torrc = get(&files, TORRC);
        assert!(torrc.ends_with("DNSPort 127.0.0.2:53\n"));
        assert!(torrc.contains("TransPort 192.168.10.1:9040") && torrc.contains("TransPort 192.168.30.1:9040"));
        assert!(!torrc.contains("0.0.0.0") && !torrc.contains("192.168.10.1:9053"), "never every address; DNS reaches Tor through dnsmasq here");
        assert!(get(&files, render::RESOLV_CONF).contains("nameserver 127.0.0.2\n"));
        assert!(tor_unit(&r) == Some((true, true)) && !unbound(&r));
        // Blocking still applies, because dnsmasq is still the one answering.
        assert!(get(&files, render::DNSMASQ_CONF).contains("conf-file=/var/lib/lignite/dns/blocklist.conf"));
    }

    #[test]
    fn ipv6_stays_out() {
        let mut demo = Config::demo();
        demo.ipv6.enabled = true;
        // One network behind Tor takes no part; the others do.
        let c = with(&demo, &networks(&["IoT"]));
        let r = resolved(&c);
        assert!(r.ipv6_active() && !r.ipv6_networks().iter().any(|n| n.name == "IoT") && r.ipv6_networks().len() == 2);
        // Everything, or the router's own traffic, through Tor rules IPv6 out, whatever the switch says.
        for s in [Settings { scope: Scope::All, ..Settings::default() }, Settings { router_traffic: RouterTraffic::Tor, ..Settings::default() }] {
            let c = with(&demo, &s);
            let r = resolved(&c);
            assert!(!r.ipv6_active());
            let files = render::render(&r, &Runtime::default());
            assert!(files.iter().find(|f| f.path == render::SYSCTL_CONF).unwrap().content.contains("forwarding = 0") && !files.iter().any(|f| f.content.contains("IPv6SendRA")));
            assert!(validate(&r).iter().any(|i| i.path == "ipv6.enabled" && i.message.contains("IPv6 stays off while everything")));
        }
    }

    #[test]
    fn settings_are_checked() {
        let demo = Config::demo();
        let s = Settings::default();
        assert_eq!((s.mode(), s.active(), s.paranoid()), ("off", false, false));
        assert_eq!(errors(&with(&demo, &s)), Vec::<String>::new());

        let mut s = networks(&[]);
        assert!(errors(&with(&demo, &s)).iter().any(|e| e.starts_with("plugins.tor.settings.networks")), "a scope of networks needs networks");
        s.networks = vec!["Guest".into()];
        let c = with(&demo, &s);
        assert_eq!(errors(&c), Vec::<String>::new());
        assert_eq!(s.zones(&c).iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), ["Guest"]);
        assert_eq!(s.mode(), "networks");

        s.networks = vec!["WAN".into(), "Nowhere".into()];
        let e = errors(&with(&demo, &s));
        assert!(e.iter().any(|m| m.contains("cannot be routed through Tor")) && e.iter().any(|m| m.contains("Unknown network Nowhere")), "{e:?}");

        let s = Settings { scope: Scope::All, networks: vec![], router_traffic: RouterTraffic::Tor, direct_ntp: true };
        let mut c = with(&demo, &s);
        assert_eq!(errors(&c), Vec::<String>::new());
        assert!(s.paranoid() && s.mode() == "paranoid");
        assert_eq!(s.zones(&c).len(), 3, "every local network, never the WAN");
        // Other features hear about the router's own traffic going through Tor.
        c.ddns.enabled = true;
        assert!(validate(&resolved(&c)).iter().any(|i| i.path == "ddns.enabled" && i.message.contains("through Tor")));

        // A network inside Tor's virtual address range is refused.
        c.networks[2].address = Some("10.200.0.1/24".into());
        c.networks[2].dhcp = None;
        assert!(errors(&c).iter().any(|m| m.contains("10.192.0.0/10")));

        // Settings that are not Tor's are an error, not a silent default.
        let mut c = demo.clone();
        c.plugins.insert(ID.into(), PluginState { enabled: true, settings: json!({ "scope": "sideways" }) });
        assert!(errors(&c).iter().any(|e| e.starts_with("plugins.tor.settings:")), "{:?}", errors(&c));
        // A version 1 file's settings are read as they were written.
        let old: Config = serde_json::from_str(r#"{"version":1,"networks":[],"tor":{"scope":"all","routerTraffic":"tor"}}"#).unwrap();
        let read: Settings = serde_json::from_value(old.plugins[ID].settings.clone()).unwrap();
        assert!(old.plugins[ID].enabled && read.paranoid() && read.direct_ntp);
    }

    #[test]
    fn status_and_buttons() {
        let dir = std::env::temp_dir().join(format!("lignite-tor-plugin-{}", std::process::id()));
        let demo = Config::demo();
        let c = with(&demo, &networks(&["Guest"]));
        let mut request = Request { protocol: PROTOCOL, call: Call::Status, enabled: true, config: c.clone(), settings: c.plugins[ID].settings.clone(), facts: Facts { root: Some(dir.display().to_string()), ..Facts::debian() }, action: String::new(), args: serde_json::Value::Null };
        // No Tor there: said plainly, with what the settings ask for beside it.
        let s = answer(&request).status;
        assert_eq!((s["running"].as_bool(), s["mode"].as_str(), s["networks"][0].as_str()), (Some(false), Some("networks"), Some("Guest")));
        request.facts.demo = true;
        assert_eq!(answer(&request).status["bootstrap"], 100);
        request.enabled = false;
        assert_eq!(answer(&request).status["mode"], "off");

        request.enabled = true;
        request.call = Call::Action;
        request.action = NEW_IDENTITY.into();
        assert_eq!(answer(&request).error, None, "the demo has nothing to ask");
        request.facts.demo = false;
        assert!(answer(&request).error.is_some(), "no Tor to ask");
        request.action = "self-destruct".into();
        assert!(answer(&request).error.unwrap().contains("no action named"));
        assert_eq!(manifest().problem(), None);
    }
}
