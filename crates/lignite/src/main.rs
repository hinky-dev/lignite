//! `lignite`: one binary that is both the management daemon and the
//! command-line tool for the same configuration.

/// `println!` that does not treat a vanished reader as fatal. The standard
/// macro panics when stdout is a closed pipe (`lignite status | head -1`); a
/// router tool must neither print a panic for that nor, worse, die half-way
/// through an apply because its progress output had nowhere to go.
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// `eprintln!` with the same tolerance for a closed stderr.
macro_rules! err {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod apply;
mod auth;
mod chassis;
mod daemon;
mod ddns;
mod devices;
mod drives;
mod dnsblock;
mod fetch;
mod identify;
mod live;
mod media;
mod nic;
mod oui;
mod plugins;
mod portal;
mod services;
mod s3;
mod shares;
mod sys;
mod telemetry;
mod traffic;
mod update;
mod vpn;
mod wifi;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use lignite_core::config::Config;
use lignite_core::render::{self, Runtime};
use lignite_core::{has_errors, validate, Issue, Severity};
use std::io::{BufRead, IsTerminal, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use sys::Sys;

#[derive(Parser)]
#[command(name = "lignite", version, about = "Lignite router management")]
struct Cli {
    /// Operate on this directory instead of the real filesystem.
    #[arg(long, global = true, value_name = "DIR")]
    root: Option<PathBuf>,
    /// Write files but run no system command.
    #[arg(long, global = true)]
    dry_run: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the management daemon (API, web console, captive portal).
    Daemon {
        /// Demo mode: sample configuration, invented telemetry, no login, no system changes.
        #[arg(long)]
        demo: bool,
        /// HTTPS listen address (default: 0.0.0.0 and the configured console port).
        #[arg(long, value_name = "ADDR")]
        listen: Option<SocketAddr>,
        /// Serve plain HTTP on this address instead of HTTPS. Development only.
        #[arg(long, value_name = "ADDR")]
        http: Option<SocketAddr>,
    },
    /// Write a first configuration. Nothing is activated until `lignite apply`.
    Init {
        /// Interface facing the internet.
        #[arg(long)]
        wan: String,
        /// Interface facing the local network.
        #[arg(long)]
        lan: String,
        /// The router's address on the local network.
        #[arg(long, default_value = "192.168.10.1/24")]
        lan_address: String,
        /// An interface that is neither of those but may still reach SSH and the
        /// console, such as the Wi-Fi link the machine is being set up over. May be given more than once.
        #[arg(long = "manage-from", value_name = "INTERFACE")]
        manage_from: Vec<String>,
        /// Let SSH and the console in from the internet-facing side as well.
        /// For a machine that is set up and looked after from there, such as
        /// one whose only cable goes to the network it sits behind.
        #[arg(long)]
        wan_management: bool,
        /// The local network is a Wi-Fi network this machine offers (an
        /// access point) under this name. For a LAN interface that is a radio.
        #[arg(long, value_name = "NAME", requires = "wifi_country")]
        wifi_name: Option<String>,
        /// The country the radio is in, as its two-letter code: it decides
        /// which channels may be used.
        #[arg(long, value_name = "CODE", requires = "wifi_name")]
        wifi_country: Option<String>,
        /// The Wi-Fi network takes no passphrase. Without this, store one
        /// with `lignite wifi passphrase LAN` before applying.
        #[arg(long, requires = "wifi_name")]
        wifi_open: bool,
        /// Read the Wi-Fi network's passphrase as one line from standard
        /// input and store it with the configuration.
        #[arg(long, requires = "wifi_name", conflicts_with = "wifi_open")]
        wifi_passphrase_stdin: bool,
        /// Replace an existing configuration.
        #[arg(long)]
        force: bool,
    },
    /// Check a configuration file (default: the current configuration).
    Check { file: Option<PathBuf> },
    /// Print the files a configuration would generate, or write them under a directory.
    Render {
        file: Option<PathBuf>,
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
    /// Activate the current configuration (or FILE), then wait for confirmation.
    Apply {
        file: Option<PathBuf>,
        /// Seconds to wait for Enter before rolling back.
        #[arg(long, default_value_t = apply::DEFAULT_CONFIRM_SECS)]
        confirm: u64,
        /// Do not wait: keep the new configuration unconditionally.
        #[arg(long)]
        yes: bool,
    },
    /// Keep a configuration that is waiting for confirmation.
    Confirm,
    /// Return to the previous configuration.
    Rollback,
    /// Show what is applied and what is pending.
    Status,
    /// List physical network interfaces.
    Interfaces,
    /// List the machines on the local networks: reserved, leased, and seen.
    Devices {
        /// First ask every address whether a machine is there: on NETWORK, or
        /// on every local network when none is named.
        #[arg(long, value_name = "NETWORK", num_args = 0..=1, default_missing_value = "")]
        scan: Option<String>,
        /// Also try the usual web ports on every machine that is online, and
        /// show which answer.
        #[arg(long)]
        web: bool,
    },
    /// Send a Wake-on-LAN signal to a machine.
    Wake {
        /// Its hardware (MAC) address, or its name or address as `lignite devices` lists it.
        device: String,
        /// Send on this network instead of the one the machine was last seen on.
        #[arg(long)]
        network: Option<String>,
    },
    /// Set the console administrator password.
    Passwd {
        /// Read the password from standard input instead of prompting.
        #[arg(long)]
        stdin: bool,
    },
    /// Download the DNS blocklists now.
    Blocklists,
    /// Update Lignite to the newest release (or check for one).
    Update {
        /// Only report whether a newer release exists.
        #[arg(long)]
        check: bool,
        /// Install without asking.
        #[arg(long, short)]
        yes: bool,
        /// Install this release instead of the newest, e.g. v0.1.2. May be older.
        #[arg(long, value_name = "VERSION", conflicts_with = "rollback")]
        version: Option<String>,
        /// Take the release files from this directory instead of downloading them.
        #[arg(long, value_name = "DIR")]
        from: Option<PathBuf>,
        /// Return to the version that was installed before the last update.
        #[arg(long, conflicts_with_all = ["check", "from"])]
        rollback: bool,
        /// Leave the running daemon on the old version until it is next restarted.
        #[arg(long)]
        no_restart: bool,
    },
    /// Manage the access keys of S3-backed shares.
    S3Key {
        #[command(subcommand)]
        action: S3Key,
    },
    /// Manage file-sharing accounts.
    SmbUser {
        #[command(subcommand)]
        action: SmbUser,
    },
    /// Show who each file share that acts as its folder's owner acts as.
    ShareOwners {
        /// Look at the folders again first, as happens when a configuration
        /// is applied or a drive is mounted, and tell Samba if anything changed.
        #[arg(long)]
        refresh: bool,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Dynamic DNS: what was last published, and the stored passwords.
    Ddns {
        #[command(subcommand)]
        action: DdnsCommand,
    },
    /// Wi-Fi access points: whether each is running, and their passphrases.
    Wifi {
        #[command(subcommand)]
        action: Option<WifiCommand>,
    },
    /// Plugins: which are installed, and switching one on or off.
    Plugins {
        #[command(subcommand)]
        action: Option<PluginsCommand>,
    },
    /// Answer one plugin request from standard input. This is how Lignite
    /// runs the plugins it ships with: as a separate program, like any other.
    #[command(hide = true)]
    PluginRun { id: String },
    /// Do the work of one of the operating system page's buttons: look for
    /// package updates, or install them. Started as a unit of its own.
    #[command(hide = true)]
    OsJob { kind: String },
    /// The operating system under Lignite: what it is, and its package updates.
    Os {
        #[command(subcommand)]
        action: Option<OsCommand>,
    },
    /// The names this system has for what Lignite drives: services, accounts,
    /// packages. For support, and for the tests that check them against the
    /// system itself.
    #[command(hide = true)]
    Platform,
    /// Take a note of one request for an address. The DHCP server runs this
    /// for every request while devices are being told apart.
    #[command(hide = true)]
    DhcpEvent {
        /// What the DHCP server passes: the action, hardware address, address and name.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The history of connections through the router: the busiest machines,
    /// countries, sites and companies over the last hours.
    Traffic {
        /// How many hours back to look.
        #[arg(long, default_value_t = 24)]
        hours: u32,
        /// Only this machine: its hardware address or its address.
        #[arg(long)]
        device: Option<String>,
        /// Download the tables of countries and companies now.
        #[arg(long)]
        tables: bool,
        /// Print everything as JSON, as the console gets it.
        #[arg(long)]
        json: bool,
    },
    /// The services Lignite runs here: whether each is running and since when.
    Services {
        /// Restart this one (its unit name, as listed), then show the list.
        #[arg(long)]
        restart: Option<String>,
    },
    /// The sockets on the router's case: USB, network and video, what is
    /// plugged into each and how fast it can go.
    Ports {
        /// Print everything as JSON, as the console gets it.
        #[arg(long)]
        json: bool,
    },
    /// Drives attached to the router: list them, unlock and mount them.
    Drives {
        /// Also take disk images attached as loop devices (`losetup`).
        #[arg(long, global = true)]
        loops: bool,
        #[command(subcommand)]
        action: Option<DrivesCommand>,
    },
}

#[derive(Subcommand)]
enum DrivesCommand {
    /// Show every attached drive: whether it is encrypted, its filesystem,
    /// and where it is mounted. This is what `lignite drives` alone does.
    List {
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Mount a drive, unlocking it first when it is encrypted. The passphrase
    /// is prompted for, never taken from the command line.
    Mount {
        /// The drive, as `lignite drives` names it: /dev/sdb1, /dev/md127.
        device: String,
        /// A folder under /mnt, /media or /srv. The one used last time when left out.
        destination: Option<String>,
        /// Mount it so that nothing on it can be changed.
        #[arg(long)]
        read_only: bool,
        /// Read the passphrase from standard input instead of prompting.
        #[arg(long)]
        stdin: bool,
    },
    /// Unmount a drive, and lock it again if Lignite unlocked it.
    Unmount { device: String },
    /// Stop the console reminding that a drive is attached and not mounted.
    /// Where it was mounted stays remembered.
    Leave { device: String },
    /// Start software RAID arrays whose drives are attached and that are not running.
    StartArrays,
}

#[derive(Subcommand)]
enum OsCommand {
    /// Look for package updates, then show what was found.
    Check,
    /// Install every package update. Configuration files already changed are kept as they are.
    Upgrade,
}

#[derive(Subcommand)]
enum PluginsCommand {
    /// Show every plugin, whether it is on, and anything wrong with it.
    List {
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Switch a plugin on. Nothing changes until `lignite apply`.
    Enable { id: String },
    /// Switch a plugin off. Nothing changes until `lignite apply`.
    Disable { id: String },
}

#[derive(Subcommand)]
enum DdnsCommand {
    /// Show each name, what was last published for it, and whether its
    /// account has a password or token stored.
    Status,
    /// Store the password or token for the account that keeps NAME up to
    /// date. It is prompted for, never taken from the command line.
    Secret {
        /// One of the account's names, or its id.
        name: String,
        /// Read it from standard input instead of prompting.
        #[arg(long)]
        stdin: bool,
        /// Remove the stored password or token instead.
        #[arg(long, conflicts_with = "stdin")]
        remove: bool,
    },
}

#[derive(Subcommand)]
enum WifiCommand {
    /// Show each access point, whether it is running, and how many devices have joined it.
    Status,
    /// Store the passphrase of the access point on NETWORK. It is prompted
    /// for, never taken from the command line.
    Passphrase {
        /// The network the access point is on, or its Wi-Fi name.
        network: String,
        /// Read it from standard input instead of prompting.
        #[arg(long)]
        stdin: bool,
        /// Remove the stored passphrase instead. The access point stops.
        #[arg(long, conflicts_with = "stdin")]
        remove: bool,
    },
}

#[derive(Subcommand)]
enum S3Key {
    /// Store the access key for a share. Asks for both parts; nothing is echoed for the secret.
    Set {
        share: String,
        /// Read two lines from standard input instead of asking: the key ID, then the secret.
        #[arg(long)]
        stdin: bool,
    },
    /// Remove a share's stored access key.
    Remove { share: String },
    /// Try the stored key against the share's bucket without mounting it.
    Test { share: String },
}

#[derive(Subcommand)]
enum SmbUser {
    /// List the accounts that can sign in to the file shares.
    List {
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        samba: SambaConf,
    },
    /// Create the account if needed and set its password.
    Add {
        name: String,
        #[command(flatten)]
        password: PasswordFrom,
        #[command(flatten)]
        samba: SambaConf,
    },
    /// Set a new password for an account.
    Password {
        name: String,
        #[command(flatten)]
        password: PasswordFrom,
        #[command(flatten)]
        samba: SambaConf,
    },
    /// Remove the account's file-sharing access, and the account itself if Lignite made it.
    Remove {
        name: String,
        #[command(flatten)]
        samba: SambaConf,
    },
}

#[derive(clap::Args)]
struct PasswordFrom {
    /// Read the password from standard input (one line) instead of asking for it.
    #[arg(long)]
    password_stdin: bool,
}

impl PasswordFrom {
    fn read(&self, name: &str) -> Result<String> {
        if self.password_stdin {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            return Ok(line.trim_end_matches(['\n', '\r']).to_string());
        }
        let first = rpassword::prompt_password(format!("Password for {name}: "))?;
        if first != rpassword::prompt_password("Repeat: ")? {
            bail!("the two did not match");
        }
        Ok(first)
    }
}

#[derive(clap::Args)]
struct SambaConf {
    /// Use this Samba settings file instead of the system's. For tests.
    #[arg(long, hide = true, value_name = "FILE")]
    smb_conf: Option<String>,
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        err!("lignite: {e:#}");
        std::process::exit(1);
    }
}

fn print_issues(issues: &[Issue]) {
    for i in issues {
        let tag = if i.severity == Severity::Error { "error" } else { "warning" };
        err!("  {tag}: {}: {}", i.path, i.message);
    }
}

fn read_config(sys: &Sys, file: &Option<PathBuf>) -> Result<Config> {
    match file {
        Some(path) => serde_json::from_str(&std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?).with_context(|| format!("parsing {}", path.display())),
        None => apply::load_config(sys),
    }
}

fn require_root(sys: &Sys) -> Result<()> {
    // Only the real system needs privileges; a scratch root does not.
    if sys.exec && sys.root == *"/" && !std::fs::metadata("/proc/self").is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0) {
        bail!("this command must run as root");
    }
    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    // Plugin mode touches nothing: a request in, an answer out.
    if let Command::PluginRun { id } = &cli.command {
        return plugins::run_shipped(id);
    }
    let demo = matches!(cli.command, Command::Daemon { demo: true, .. });
    let root = match (&cli.root, demo) {
        (Some(r), _) => Some(r.clone()),
        // Demo mode must never touch the real system.
        (None, true) => Some(std::env::current_dir()?.join("dev-root")),
        (None, false) => None,
    };
    let sys = Sys::new(root, !(cli.dry_run || demo));

    match cli.command {
        Command::Daemon { demo, listen, http } => {
            require_root(&sys)?;
            if http.is_some_and(|a| !a.ip().is_loopback()) && !demo {
                bail!("--http is for development and only binds loopback addresses outside demo mode");
            }
            // ring keeps the build free of a C toolchain beyond cc; the console's
            // TLS is a self-signed LAN endpoint, so post-quantum key exchange
            // (the reason rustls now prefers aws-lc-rs) is not a concern yet.
            #[allow(deprecated)]
            let provider = rustls::crypto::ring::default_provider();
            provider.install_default().map_err(|_| anyhow!("could not initialise TLS"))?;
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            runtime.block_on(daemon::run(daemon::Options { sys, demo, http, listen }))
        }
        Command::Init { wan, lan, lan_address, manage_from, wan_management, wifi_name, wifi_country, wifi_open, wifi_passphrase_stdin, force } => {
            require_root(&sys)?;
            if sys.exists(apply::CONFIG_PATH) && !force {
                bail!("a configuration already exists; pass --force to replace it");
            }
            let mut cfg = Config::starter(&wan, &lan, &lan_address);
            cfg.system.management_interfaces = manage_from;
            if wan_management {
                for n in cfg.networks.iter_mut().filter(|n| n.kind == lignite_core::config::NetworkKind::Wan) {
                    n.management = true;
                }
            }
            if wifi_name.is_none() && wifi::is_wireless(&sys, &lan) {
                bail!("{lan} is a Wi-Fi interface, so the local network on it is a Wi-Fi network this machine offers. Give it a name and the country it is in: --wifi-name NAME --wifi-country CODE");
            }
            let mut access_point = None;
            if let (Some(ssid), Some(country)) = (wifi_name, wifi_country) {
                use lignite_core::config::{AccessPoint, WifiBand, WifiSecurity};
                // 5 GHz on a channel every country allows, unless the radio is known to have only 2.4.
                let only_24 = wifi::radio(&sys, &lan).is_some_and(|r| !r.has_band(WifiBand::Band5));
                let (band, channel, width) = if only_24 { (WifiBand::Band24, 6, 20) } else { (WifiBand::Band5, 36, 80) };
                let ap = AccessPoint { id: format!("ap-{:08x}", rand::random::<u32>()), ssid, band, channel, width, country: country.to_ascii_uppercase(), security: if wifi_open { WifiSecurity::Open } else { WifiSecurity::Wpa2 }, hidden: false, isolate: false };
                if let Some(n) = cfg.networks.iter_mut().find(|n| n.kind == lignite_core::config::NetworkKind::Lan) {
                    n.access_point = Some(ap.clone());
                }
                if wifi_passphrase_stdin {
                    // Stored before the configuration is looked over, so that
                    // nothing below says it is missing.
                    let mut line = String::new();
                    std::io::stdin().lock().read_line(&mut line)?;
                    wifi::set_passphrase(&sys, &ap.id, line.trim_end_matches(['\r', '\n']))?;
                }
                access_point = Some(ap);
            }
            if let Some(name) = std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()).filter(|h| lignite_core::net::valid_hostname(h)) {
                cfg.system.hostname = name;
            }
            let issues = validate(&plugins::resolve(&sys, &cfg));
            print_issues(&issues);
            if has_errors(&issues) {
                bail!("the starter configuration is not valid for these settings");
            }
            let generation = apply::stage(&sys, &cfg)?;
            out!("Wrote {} (generation {generation}). Nothing is active yet: run `lignite apply`.", apply::CONFIG_PATH);
            if let Some(ap) = access_point.filter(|ap| !wifi::ready(&sys, ap)) {
                out!("The Wi-Fi network {} has no passphrase stored yet, and is not started without one: run `lignite wifi passphrase LAN` first.", ap.ssid);
            }
            Ok(())
        }
        Command::Check { file } => {
            let cfg = read_config(&sys, &file)?;
            let issues = validate(&plugins::resolve(&sys, &cfg));
            print_issues(&issues);
            if has_errors(&issues) {
                bail!("configuration has errors");
            }
            out!("Configuration is valid ({} warning(s)).", issues.len());
            Ok(())
        }
        Command::Render { file, out } => {
            let cfg = read_config(&sys, &file)?;
            let resolved = plugins::resolve(&sys, &cfg);
            let issues = validate(&resolved);
            print_issues(&issues);
            if has_errors(&issues) {
                bail!("configuration has errors");
            }
            let files = render::render(&resolved, &Runtime::default());
            match out {
                Some(dir) => {
                    let target = Sys::new(Some(dir.clone()), false);
                    for f in &files {
                        target.write(&f.path, &f.content, f.mode)?;
                    }
                    out!("Wrote {} files under {}.", files.len(), dir.display());
                }
                None => {
                    for f in &files {
                        out!("##### {}\n{}", f.path, f.content);
                    }
                }
            }
            Ok(())
        }
        Command::Apply { file, confirm, yes } => {
            require_root(&sys)?;
            let cfg = read_config(&sys, &file)?;
            let out = match apply::apply(&sys, &cfg, (!yes).then_some(confirm)) {
                Ok(out) => out,
                Err(e) => {
                    if let Some(apply::Invalid(issues)) = e.downcast_ref() {
                        print_issues(issues);
                    }
                    return Err(e);
                }
            };
            print_issues(&out.issues);
            out!("Generation {} is active{}.", out.generation, if out.ok { "" } else { " (with problems, see above)" });
            if out.confirm_seconds == 0 {
                return Ok(());
            }
            wait_for_confirmation(&sys, out.confirm_seconds)
        }
        Command::Confirm => {
            require_root(&sys)?;
            apply::confirm(&sys)?;
            out!("Configuration kept.");
            Ok(())
        }
        Command::Rollback => {
            require_root(&sys)?;
            let out = apply::rollback(&sys)?;
            out!("Now on generation {}.", out.generation);
            Ok(())
        }
        Command::Status => {
            let state = apply::load_state(&sys);
            match state.generation {
                None => out!("No configuration yet. Run `lignite init`."),
                Some(g) => out!("Generation {g}, {}.", if state.applied { "applied" } else { "staged (not applied)" }),
            }
            if let Some(p) = state.pending {
                let back = if p.previous_generation == apply::PRE_LIGNITE { "the pre-Lignite network setup".to_string() } else { format!("generation {}", p.previous_generation) };
                out!("Waiting for confirmation: {} s left, then {back} returns.", p.deadline.saturating_sub(sys::now()));
            }
            if let Ok(cfg) = apply::load_config(&sys) {
                print_issues(&validate(&plugins::resolve(&sys, &cfg)));
                for z in cfg.zones() {
                    out!("  {:<10} {:<16} {}", z.name, z.ifname, z.cidr.map(|c| format!("{}/{}", c.addr, c.prefix)).unwrap_or_else(|| "dhcp".into()));
                }
                for s in s3::status(&sys, &cfg, false) {
                    let state = if !s.credentials { "no access key stored".to_string() } else if s.mounted { format!("connected, {} waiting to upload, {} bytes buffered", s.waiting_uploads, s.buffered_bytes) } else { "not connected".to_string() };
                    out!("  S3 share {:<12} {}{}  {state}", s.share, s.bucket, if s.prefix.is_empty() { String::new() } else { format!("/{}", s.prefix) });
                }
            }
            Ok(())
        }
        Command::Interfaces => {
            for nic in telemetry::physical_interfaces(&sys) {
                out!(
                    "{:<16} {:<10} {:<18} {:<10} {}",
                    nic.name,
                    nic.driver.as_deref().unwrap_or("-"),
                    nic.mac.as_deref().unwrap_or("-"),
                    nic.speed_mbps.map(|s| format!("{s} Mb/s")).unwrap_or_else(|| "-".into()),
                    if nic.up { "link up" } else { "no link" }
                );
            }
            Ok(())
        }
        Command::Devices { scan, web } => {
            let cfg = apply::load_config(&sys)?;
            let mut tracker = devices::Tracker::load(&sys);
            if let Some(name) = scan {
                let plan = devices::scan_plan(&cfg, Some(name.as_str()).filter(|n| !n.is_empty()))?;
                for zone in &plan.zones {
                    err!("Asked {} addresses on {}.", devices::scan(&sys, zone)?, zone.name);
                }
                for name in &plan.skipped {
                    err!("Skipped {name}: it has more than 254 addresses.");
                }
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
            let leases = telemetry::leases(&sys, &cfg, false);
            tracker.observe(sys::now(), &devices::local_zones(&cfg), &devices::neighbours(&sys), &leases);
            let tracker = std::sync::Mutex::new(tracker);
            if web {
                err!("Looked at {} machine(s) for web pages.", devices::check_ports(&sys, &cfg, &leases, false, &tracker, None));
            }
            let list = tracker.lock().unwrap().list(sys::now(), &cfg, &leases);
            if list.is_empty() {
                out!("No machines known yet.");
            }
            let vendors = oui::Vendors::load(&sys);
            for mut d in list {
                d.vendor = vendors.lookup(&d.mac);
                d.identify();
                let seen = match (d.online, d.last_seen) {
                    (true, _) => "online".to_string(),
                    (false, Some(t)) => format!("last seen {} ago", ago(sys::now().saturating_sub(t))),
                    (false, None) => "never seen".to_string(),
                };
                let pages = match &d.ports {
                    Some(ports) if !ports.is_empty() => format!("  web: {}", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(",")),
                    Some(_) => "  web: none".to_string(),
                    None => String::new(),
                };
                // What it is, and what that rests on: a label, an announcement, its request, its name or its vendor.
                let kind = match (d.kind, d.kind_from) {
                    (Some(kind), Some(from)) => format!("  kind: {kind} ({from})"),
                    _ => String::new(),
                };
                out!(
                    "{:<20} {:<15} {:<17} {:<10} {:<8} {seen:<22} {}{pages}{kind}",
                    d.name.as_deref().unwrap_or("-"),
                    d.address.as_deref().unwrap_or("-"),
                    d.mac,
                    d.zone.as_deref().unwrap_or("-"),
                    d.addressing,
                    d.vendor.clone().unwrap_or_default()
                );
            }
            Ok(())
        }
        Command::Wake { device, network } => {
            let cfg = apply::load_config(&sys)?;
            let mut tracker = devices::Tracker::load(&sys);
            let leases = telemetry::leases(&sys, &cfg, false);
            tracker.observe(sys::now(), &devices::local_zones(&cfg), &devices::neighbours(&sys), &leases);
            let mac = match devices::normalise_mac(&device) {
                Some(mac) => mac,
                None => {
                    let list = tracker.list(sys::now(), &cfg, &leases);
                    let matches: Vec<_> = list.iter().filter(|d| d.address.as_deref() == Some(device.as_str()) || d.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&device))).collect();
                    match matches.as_slice() {
                        [one] => one.mac.clone(),
                        [] => bail!("no machine called {device} is known; give its hardware (MAC) address, or see `lignite devices`"),
                        _ => bail!("{} machines are called {device}; give the hardware (MAC) address instead", matches.len()),
                    }
                }
            };
            let zones = devices::wake_zones(&cfg, &tracker, &mac, network.as_deref())?;
            let woken = devices::wake(&sys, &mac, &zones)?;
            if woken.sent {
                out!("Wake signal sent to {} on {}.", woken.mac, woken.networks.join(", "));
            } else {
                out!("Dry run: a wake signal for {} would go out on {}.", woken.mac, woken.networks.join(", "));
            }
            Ok(())
        }
        Command::Passwd { stdin } => {
            require_root(&sys)?;
            let password = if stdin {
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_string()
            } else {
                let first = rpassword::prompt_password("New console password: ")?;
                if first != rpassword::prompt_password("Repeat: ")? {
                    bail!("the passwords do not match");
                }
                first
            };
            auth::set_password(&sys, &password)?;
            out!("Console password set.");
            Ok(())
        }
        Command::PluginRun { .. } => unreachable!("handled before anything else"),
        Command::Platform => {
            use lignite_core::platform::Unit;
            let p = plugins::platform(&sys);
            // Every package Lignite may install, by Debian's name and by this system's (null: it has none).
            let packages: serde_json::Map<String, serde_json::Value> = ["nftables", "dnsmasq", "unbound", "dns-root-data", "suricata", "samba", "wireguard-tools", "tor", "rclone", "fuse3", "cryptsetup-bin", "avahi-daemon", "wsdd2", "hostapd", "iw", "wireless-regdb", "rfkill", "ethtool", "irqbalance", "conntrack", "iproute2", "tcpdump", "ieee-data", "chrony", "minidlna", "ddclient"]
                .iter()
                .map(|name| (name.to_string(), serde_json::json!(p.package(name))))
                .collect();
            let report = serde_json::json!({
                "os": p.os, "arch": p.arch, "family": if p.is_arch() { "arch" } else { "debian" },
                "units": { "smb": p.unit(Unit::Smb), "nmb": p.unit(Unit::Nmb), "ssh": p.unit(Unit::Ssh), "tor": p.unit(Unit::Tor), "wsDiscovery": p.unit(Unit::WsDiscovery), "dnsmasq": "dnsmasq.service", "unbound": "unbound.service", "avahi": "avahi-daemon.service", "minidlna": lignite_core::render::MINIDLNA_UNIT, "ddclient": lignite_core::ddns::DDCLIENT_UNIT, "nftables": "nftables.service", "networkd": "systemd-networkd.service" },
                "accounts": { "tor": p.tor_account(), "resolver": "unbound" },
                "programs": { "wsDiscovery": p.ws_discovery_program() },
                "files": { "ddclient": p.ddclient_conf() },
                "packages": packages,
                "installs": p.install_hint(&["PACKAGE"]),
            });
            out!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::OsJob { kind } => {
            if kind != plugins::os::CHECK && kind != plugins::os::UPGRADE {
                bail!("os-job does `check` or `upgrade`");
            }
            if !plugins::os::run_job(&sys, &kind) {
                bail!("the package manager did not finish; see {}", plugins::os::LOG);
            }
            Ok(())
        }
        Command::Traffic { hours, device, tables, json } => {
            if tables {
                require_root(&sys)?;
                err!("Downloading the tables of countries and companies from db-ip.com");
                let meta = traffic::geo::refresh(&sys);
                if let Some(problem) = meta.error {
                    bail!("the tables could not be downloaded: {problem}");
                }
                err!("The tables of {} are in place.", meta.month.unwrap_or_default());
            }
            // The daemon holds the history in memory; this reads what it has written to disk, which is at most a few seconds behind.
            let cfg = apply::load_config(&sys)?;
            let time = sys::now();
            let state = traffic::State::from_disk(&sys, &cfg, time);
            let question = traffic::Query { from: (time as u32).saturating_sub(hours.saturating_mul(3600)), to: time as u32, device: device.unwrap_or_default(), ..Default::default() };
            let answer = state.ask(&question, time + 3600);
            if json {
                out!("{}", serde_json::to_string_pretty(&answer)?);
                return Ok(());
            }
            let size = |bytes: u64| match bytes {
                b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
                b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
                b if b >= 1 << 10 => format!("{:.1} kB", b as f64 / 1024.0),
                b => format!("{b} B"),
            };
            out!("Recording:    {}", if cfg.traffic.enabled { "on" } else { "off (switch it on under Traffic in the console)" });
            out!("Last {hours} h:    {} connections, {} sent, {} received", answer.connections, size(answer.bytes_out), size(answer.bytes_in));
            let list = |title: &str, rows: &[traffic::Top], blank: &str| {
                if rows.is_empty() {
                    return;
                }
                out!("\n{title}");
                for t in rows {
                    let name = if t.key.is_empty() { blank.to_string() } else { t.key.clone() };
                    let name = match &t.label { Some(l) => format!("{name}  {l}"), None => name };
                    out!("  {:<44} {:>8} conn.  {:>10} sent  {:>10} received", name.chars().take(44).collect::<String>(), t.connections, size(t.bytes_out), size(t.bytes_in));
                }
            };
            list("Machines", &answer.devices, "unknown");
            list("Countries", &answer.countries, "unknown");
            list("Sites", &answer.sites, "unknown");
            list("Companies (network number and holder)", &answer.owners, "unknown");
            if answer.unnamed > 0 {
                out!("\n{} connections went to addresses no machine looked up a name for.", answer.unnamed);
            }
            Ok(())
        }
        Command::Services { restart } => {
            let cfg = apply::load_config(&sys)?;
            let resolved = plugins::resolve(&sys, &cfg);
            if let Some(unit) = restart {
                require_root(&sys)?;
                let unit = if unit.contains('.') { unit } else { format!("{unit}.service") };
                match services::restart(&sys, &resolved, &unit) {
                    Ok(done) => err!("{done}"),
                    Err(problem) => bail!("{problem}"),
                }
            }
            out!("{}", services::table(&services::list(&sys, &resolved), sys::now()).trim_end());
            Ok(())
        }
        Command::Ports { json } => {
            let ports = chassis::read(&sys, &chassis::Placements::load(&sys));
            if json {
                out!("{}", serde_json::to_string_pretty(&ports)?);
            } else {
                out!("{}", chassis::table(&ports).trim_end());
            }
            Ok(())
        }
        Command::Os { action } => {
            let job = match action {
                None => None,
                Some(OsCommand::Check) => Some(plugins::os::CHECK),
                Some(OsCommand::Upgrade) => Some(plugins::os::UPGRADE),
            };
            if let Some(kind) = job {
                require_root(&sys)?;
                err!("{}; what the package manager says is in {}", if kind == plugins::os::UPGRADE { "Installing updates" } else { "Looking for updates" }, plugins::os::LOG);
                plugins::os::run_job(&sys, kind);
            }
            let report = plugins::os::report(&sys);
            let text = |v: &serde_json::Value| v.as_str().unwrap_or("unknown").to_string();
            out!("System:        {}", text(&report["os"]["name"]));
            out!("Architecture:  {} ({})", text(&report["arch"]["name"]), text(&report["arch"]["machine"]));
            out!("Kernel:        {}", text(&report["kernel"]));
            out!("Hardware:      {}", text(&report["hardware"]));
            out!("Packages:      {}", match report["os"]["packager"].as_str() { Some(p) => p.to_string(), None => "neither apt nor pacman".to_string() });
            if let Some(note) = report["os"]["note"].as_str() {
                out!("Note:          {note}");
            }
            let updates = report["packages"]["updates"].as_array().cloned().unwrap_or_default();
            match report["packages"]["last"]["summary"].as_str() {
                Some(summary) => out!("Updates:       {summary}"),
                None => out!("Updates:       not looked for yet; run `lignite os check`"),
            }
            for u in &updates {
                out!("  {:<36} {} -> {}", text(&u["name"]), u["from"].as_str().unwrap_or("(new)"), text(&u["to"]));
            }
            if let Some(why) = report["restart"].as_str() {
                out!("Restart:       {why}");
            }
            if job.is_some() && report["packages"]["last"]["ok"] == false {
                bail!("the package manager did not finish; see {}", plugins::os::LOG);
            }
            Ok(())
        }
        Command::DhcpEvent { args } => {
            // Whatever happens here, the DHCP server must not be held up or told of a failure.
            let read = |name: &str| std::env::var(name).ok();
            if let Some(note) = identify::dhcp_note(&args, read("DNSMASQ_VENDOR_CLASS").as_deref(), read("DNSMASQ_REQUESTED_OPTIONS").as_deref()) {
                let _ = identify::leave_note(&sys, &note);
            }
            Ok(())
        }
        Command::Plugins { action } => {
            let cfg = apply::load_config(&sys)?;
            match action.unwrap_or(PluginsCommand::List { json: false }) {
                PluginsCommand::List { json } => {
                    let listed = plugins::list(&sys, &cfg);
                    if json {
                        out!("{}", serde_json::to_string_pretty(&listed)?);
                        return Ok(());
                    }
                    for p in listed["plugins"].as_array().into_iter().flatten() {
                        let text = |key: &str| p[key].as_str().unwrap_or_default();
                        let state = if !p["problem"].is_null() { "unusable" } else if p["enabled"] == true { "on" } else { "off" };
                        out!("{:<16} {:<9} {:<8} {}", text("id"), state, if text("origin") == "shipped" { "shipped" } else { "local" }, text("summary"));
                        if let Some(problem) = p["problem"].as_str() {
                            out!("{:<16} cannot be used: {problem}", "");
                        }
                        if let Some(note) = p["note"].as_str() {
                            out!("{:<16} {note}", "");
                        }
                    }
                    out!("Plugins from elsewhere go in {}, one folder each.", lignite_core::plugin::PLUGIN_DIR);
                    Ok(())
                }
                PluginsCommand::Enable { id } | PluginsCommand::Disable { id } if !plugins::discover(&sys).iter().any(|p| p.manifest.id == id) => {
                    bail!("no plugin named {id} is installed; `lignite plugins` lists them")
                }
                on @ (PluginsCommand::Enable { .. } | PluginsCommand::Disable { .. }) => {
                    require_root(&sys)?;
                    let (id, enabled) = match on {
                        PluginsCommand::Enable { id } => (id, true),
                        PluginsCommand::Disable { id } => (id, false),
                        PluginsCommand::List { .. } => unreachable!(),
                    };
                    if let Some(problem) = plugins::discover(&sys).into_iter().find(|p| p.manifest.id == id).and_then(|p| p.problem).filter(|_| enabled) {
                        bail!("the {id} plugin cannot be used: {problem}");
                    }
                    let mut cfg = cfg;
                    cfg.plugins.entry(id.clone()).or_default().enabled = enabled;
                    let issues = validate(&plugins::resolve(&sys, &cfg));
                    print_issues(&issues);
                    if has_errors(&issues) {
                        bail!("the configuration would have errors; nothing was changed");
                    }
                    let generation = apply::stage(&sys, &cfg)?;
                    out!("The {id} plugin is switched {} in generation {generation}. Run `lignite apply` to put that into effect.", if enabled { "on" } else { "off" });
                    Ok(())
                }
            }
        }
        Command::Ddns { action } => {
            let cfg = apply::load_config(&sys)?;
            match action {
                DdnsCommand::Status => {
                    let status = ddns::status(&sys, &cfg, false);
                    if cfg.ddns.entries.is_empty() {
                        out!("No names are set up for dynamic DNS.");
                    }
                    for h in &status.hosts {
                        let address = [h.ipv4.as_deref(), h.ipv6.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                        let when = h.updated.map(|t| format!("accepted {} ago", ago(sys::now().saturating_sub(t)))).unwrap_or_default();
                        let stored = if status.stored.contains(&h.entry) { "" } else { "  (no password or token stored)" };
                        out!("{:<32} {:<10} {:<40} {when}{stored}", h.host, h.result.as_deref().unwrap_or("-"), if address.is_empty() { "-" } else { &address });
                    }
                    Ok(())
                }
                DdnsCommand::Secret { name, stdin, remove } => {
                    require_root(&sys)?;
                    let wanted = name.to_ascii_lowercase();
                    let entry = cfg.ddns.entries.iter().find(|e| e.id == name || e.hostnames.iter().any(|h| h.eq_ignore_ascii_case(&wanted))).ok_or_else(|| anyhow::anyhow!("no dynamic DNS account keeps {name} up to date; add it in the console first"))?;
                    if remove {
                        out!("{}", if ddns::remove_secret(&sys, &entry.id)? { "Removed." } else { "Nothing was stored." });
                    } else {
                        let secret = if stdin {
                            let mut line = String::new();
                            std::io::stdin().lock().read_line(&mut line)?;
                            line.trim_end_matches(['\r', '\n']).to_string()
                        } else {
                            rpassword::prompt_password(format!("Password or token for {}: ", entry.hostnames.join(", ")))?
                        };
                        ddns::set_secret(&sys, &entry.id, &secret)?;
                        out!("Stored.");
                    }
                    // On the router itself, a running updater takes the change at once.
                    if sys.root == *"/" && apply::load_state(&sys).applied && cfg.ddns.enabled {
                        ddns::refresh(&sys, &cfg);
                    }
                    Ok(())
                }
            }
        }
        Command::Wifi { action } => {
            let cfg = apply::load_config(&sys)?;
            match action.unwrap_or(WifiCommand::Status) {
                WifiCommand::Status => {
                    let status = wifi::status(&sys, &cfg, false);
                    if status.access_points.is_empty() {
                        out!("No network is a Wi-Fi access point. Make one on the Networks page: a local network on a Wi-Fi interface.");
                    }
                    for ap in &status.access_points {
                        let state = match ap.state.as_str() {
                            "no-passphrase" => "no passphrase stored".to_string(),
                            "no-interface" => "radio not plugged in".to_string(),
                            other => other.to_string(),
                        };
                        let joined = ap.stations.map(|n| format!("{n} joined")).unwrap_or_default();
                        out!("{:<16} {:<16} {:<34} {:<22} {joined}", ap.network, ap.interface, ap.ssid, state);
                    }
                    Ok(())
                }
                WifiCommand::Passphrase { network, stdin, remove } => {
                    require_root(&sys)?;
                    let (n, ap) = lignite_core::wifi::access_points(&cfg).find(|(n, ap)| n.name.eq_ignore_ascii_case(&network) || ap.ssid == network).ok_or_else(|| anyhow::anyhow!("no network named {network} is a Wi-Fi access point; make it one in the console first"))?;
                    if remove {
                        out!("{}", if wifi::remove_passphrase(&sys, &ap.id)? { "Removed." } else { "Nothing was stored." });
                    } else {
                        let passphrase = if stdin {
                            let mut line = String::new();
                            std::io::stdin().lock().read_line(&mut line)?;
                            line.trim_end_matches(['\r', '\n']).to_string()
                        } else {
                            rpassword::prompt_password(format!("Passphrase for {} (the Wi-Fi network of {}): ", ap.ssid, n.name))?
                        };
                        wifi::set_passphrase(&sys, &ap.id, &passphrase)?;
                        out!("Stored.");
                    }
                    // On the router itself, a running access point takes the change at once.
                    if sys.root == *"/" && apply::load_state(&sys).applied && wifi::restart_for(&sys, &cfg, &ap.id) {
                        out!("The access point {} was restarted with it.", ap.ssid);
                    }
                    Ok(())
                }
            }
        }
        Command::ShareOwners { refresh, json } => {
            let cfg = apply::load_config(&sys)?;
            if refresh {
                require_root(&sys)?;
                shares::refresh(&sys, &cfg);
            }
            let owners = shares::status(&sys, &cfg, false);
            if json {
                out!("{}", serde_json::to_string_pretty(&owners)?);
                return Ok(());
            }
            if owners.is_empty() {
                out!("No file share is set to act as its folder's owner.");
            }
            for o in &owners {
                let who = match (o.state, &o.user) {
                    (shares::State::Acting, Some(user)) => format!("acts as {user}{}{}", o.group.as_ref().map(|g| format!(", group {g}")).unwrap_or_default(), if o.present { "" } else { " (as last seen; the folder is not there now)" }),
                    (shares::State::Root, _) => "its folder belongs to root, which no share acts as: it acts as whoever signs in".into(),
                    (shares::State::Failed, _) => "no account could be made for its folder's owner: it acts as whoever signs in".into(),
                    _ => "its folder is not there, so the owner is not known yet".into(),
                };
                out!("{:<20} {who}", o.share);
            }
            Ok(())
        }
        Command::Drives { loops, action } => {
            match action.unwrap_or(DrivesCommand::List { json: false }) {
                DrivesCommand::List { json } => {
                    let volumes = drives::list(&sys, loops)?;
                    if json {
                        out!("{}", serde_json::to_string_pretty(&volumes)?);
                        return Ok(());
                    }
                    if volumes.is_empty() {
                        out!("No drives are attached besides the router's own.");
                    }
                    for v in &volumes {
                        out!("{}", drive_line(v));
                    }
                }
                DrivesCommand::Mount { device, destination, read_only, stdin } => {
                    require_root(&sys)?;
                    let locked = drives::list(&sys, loops)?.iter().any(|v| v.device == device && v.state == drives::State::Locked);
                    let passphrase = match (locked, stdin) {
                        (false, _) => None,
                        (true, true) => {
                            let mut line = String::new();
                            std::io::stdin().lock().read_line(&mut line)?;
                            Some(line.trim_end_matches(['\r', '\n']).to_string())
                        }
                        (true, false) => Some(rpassword::prompt_password(format!("Passphrase for {device}: "))?),
                    };
                    let v = drives::mount(&sys, loops, &drives::MountRequest { device: &device, destination: destination.as_deref(), passphrase: passphrase.as_deref(), read_only: read_only.then_some(true) })?;
                    out!("Mounted {} at {}.", v.device, v.mountpoint.as_deref().unwrap_or("?"));
                    // A share on it that acts as its folder's owner can now see who that is,
                    // and what serves folders on it starts afresh, to see the drive and not what was under it.
                    if let Ok(cfg) = apply::load_config(&sys) {
                        if apply::load_state(&sys).applied {
                            shares::refresh(&sys, &cfg);
                            let (restarted, problems) = services::restart_using(&sys, &plugins::resolve(&sys, &cfg), v.mountpoint.as_deref().unwrap_or(""));
                            if !restarted.is_empty() {
                                out!("Restarted {}, which {} folders on it.", restarted.join(" and "), if restarted.len() == 1 { "serves" } else { "serve" });
                            }
                            for problem in problems {
                                err!("{problem}");
                            }
                        }
                    }
                }
                DrivesCommand::Unmount { device } => {
                    require_root(&sys)?;
                    let (v, stopped) = match apply::load_config(&sys) {
                        Ok(cfg) => services::unmount(&sys, &plugins::resolve(&sys, &cfg), loops, &device)?,
                        Err(_) => (drives::unmount(&sys, loops, &device)?, vec![]),
                    };
                    out!("{}", if v.state == drives::State::Locked { "Unmounted and locked." } else { "Unmounted." });
                    if !stopped.is_empty() {
                        out!("{} had files open on it and {} stopped for a moment to let it go.", stopped.join(" and "), if stopped.len() == 1 { "was" } else { "were" });
                    }
                }
                DrivesCommand::Leave { device } => {
                    require_root(&sys)?;
                    drives::leave(&sys, loops, &device)?;
                    out!("The console will not remind about {device}.");
                }
                DrivesCommand::StartArrays => {
                    require_root(&sys)?;
                    drives::start_arrays(&sys)?;
                    for v in drives::list(&sys, loops)?.iter().filter(|v| v.raid.is_some()) {
                        out!("{}", drive_line(v));
                    }
                }
            }
            Ok(())
        }
        Command::Blocklists => {
            require_root(&sys)?;
            let cfg = apply::load_config(&sys)?;
            let meta = dnsblock::refresh(&sys, &cfg);
            for l in &meta.lists {
                match &l.error {
                    Some(e) => out!("  failed  {}  ({e})", l.url),
                    None => out!("  {:>7} {}", l.entries, l.url),
                }
            }
            out!("{} domains blocked.", meta.entries);
            Ok(())
        }
        Command::Update { check, yes, version, from, rollback, no_restart } => {
            let source = match from {
                Some(dir) => update::Source::Dir(dir),
                None => update::Source::configured(&sys)?,
            };
            let current = update::Version::current();
            if check {
                let latest = update::latest(&sys, &source)?;
                out!("Installed: {current}   Newest: {latest}   ({})", source.describe());
                out!("{}", if latest > current { "An update is available: run `lignite update`." } else { "Lignite is up to date." });
                return Ok(());
            }
            require_root(&sys)?;
            let done = if rollback {
                let Some(previous) = update::previous(&sys) else { bail!("there is no earlier version to return to") };
                if !confirmed(yes, &format!("Return from version {current} to {previous}?"))? {
                    return Ok(());
                }
                update::rollback(&sys)?
            } else {
                let target = match &version {
                    Some(v) => update::Version::parse(v).ok_or_else(|| anyhow!("{v} is not a version like v0.1.2"))?,
                    None => update::latest(&sys, &source)?,
                };
                if target == current {
                    out!("Lignite {current} is already the newest release.");
                    return Ok(());
                }
                if target < current && version.is_none() {
                    out!("The newest release ({target}) is older than the installed version ({current}); nothing to do.");
                    return Ok(());
                }
                if !confirmed(yes, &format!("Update Lignite from {current} to {target}?"))? {
                    return Ok(());
                }
                // Each step is printed as it finishes, with the time it took.
                let mut done = update::install(&sys, &source, Some(target), version.is_some(), &mut |p| {
                    if let update::Progress::Finished(line) = p {
                        out!("  {line}");
                    }
                })?;
                done.log.clear();
                done
            };
            done.log.iter().for_each(|l| out!("  {l}"));
            let restart = std::time::Instant::now();
            if no_restart {
                out!("Version {} is installed. The running daemon stays on {} until `systemctl restart lignite`.", done.to, done.from);
            } else if update::restart_daemon(&sys, true) {
                out!("  management daemon restarted ({})", update::seconds(restart.elapsed()));
                out!("Lignite {} is installed and the management daemon has been restarted. The network was not interrupted.", done.to);
            } else if sys.exec && sys.root == std::path::Path::new("/") {
                bail!("version {} is installed, but the daemon did not restart; check `systemctl status lignite`, or run `lignite update --rollback`", done.to);
            } else {
                out!("Version {} is installed under {}.", done.to, sys.root.display());
            }
            Ok(())
        }
        Command::S3Key { action } => {
            require_root(&sys)?;
            match action {
                S3Key::Set { share, stdin } => {
                    let (id, secret) = if stdin {
                        let mut lines = std::io::stdin().lock().lines();
                        let mut next = || lines.next().transpose().map(|l| l.unwrap_or_default().trim().to_string());
                        (next()?, next()?)
                    } else {
                        let _ = write!(std::io::stdout(), "Access key ID: ");
                        let _ = std::io::stdout().flush();
                        let mut id = String::new();
                        std::io::stdin().lock().read_line(&mut id)?;
                        (id.trim().to_string(), rpassword::prompt_password("Secret access key: ")?.trim().to_string())
                    };
                    s3::set_credentials(&sys, &share, &id, &secret)?;
                    out!("Access key stored for share {share}. Run `lignite apply` (or apply from the console) to mount its bucket.");
                }
                S3Key::Remove { share } => {
                    let removed = s3::remove_credentials(&sys, &share)?;
                    out!("{}", if removed { format!("Access key removed for share {share}.") } else { format!("No access key was stored for share {share}.") });
                }
                S3Key::Test { share } => {
                    let cfg = apply::load_config(&sys)?;
                    let found = cfg.samba.shares.iter().find(|s| s.name == share).ok_or_else(|| anyhow!("there is no share named {share} in the configuration"))?;
                    out!("{}", s3::test_connection(&sys, found)?);
                }
            }
            Ok(())
        }
        Command::SmbUser { action } => {
            require_root(&sys)?;
            use plugins::people::Samba;
            let fail = |e: String| anyhow!(e);
            match action {
                SmbUser::List { json, samba } => {
                    let people = Samba { sys: &sys, conf: samba.smb_conf.as_deref() }.list().map_err(fail)?;
                    if json {
                        out!("{}", serde_json::to_string_pretty(&people)?);
                    } else if people.is_empty() {
                        out!("Nobody yet. Add someone with: lignite smb-user add NAME");
                    } else {
                        for p in people {
                            out!("{:<32}  {}", p.name, match p.state { "ok" => "can sign in", "disabled" => "switched off", _ => "has no password" });
                        }
                    }
                }
                SmbUser::Add { name, password, samba } => {
                    let secret = password.read(&name)?;
                    Samba { sys: &sys, conf: samba.smb_conf.as_deref() }.add(&name, &secret, None).map_err(fail)?;
                    out!("{name} can sign in to the file shares that name them, and to those open to any account.");
                }
                SmbUser::Password { name, password, samba } => {
                    let secret = password.read(&name)?;
                    Samba { sys: &sys, conf: samba.smb_conf.as_deref() }.password(&name, &secret).map_err(fail)?;
                    out!("The password of {name} is changed.");
                }
                SmbUser::Remove { name, samba } => {
                    Samba { sys: &sys, conf: samba.smb_conf.as_deref() }.remove(&name).map_err(fail)?;
                    out!("Removed file-sharing access for {name}.");
                }
            }
            Ok(())
        }
    }
}

/// Asks a yes/no question on the terminal. Without a terminal the caller must
/// have passed `--yes`.
fn confirmed(yes: bool, question: &str) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("{question} Pass --yes to go ahead without a terminal.");
    }
    let _ = write!(std::io::stdout(), "{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes"))
}

/// Holds the terminal until the administrator proves they can still reach the
/// router. If the line never comes (say, the SSH session died with the old
/// network), the previous configuration is restored.
fn wait_for_confirmation(sys: &Sys, seconds: u64) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        out!("Not confirmed yet: run `lignite confirm` within {seconds} s or the previous configuration returns.");
        return Ok(());
    }
    let _ = write!(std::io::stdout(), "Press Enter within {seconds} s to keep this configuration (anything else rolls back): ");
    let _ = std::io::stdout().flush();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(read.is_ok_and(|n| n > 0) && line.trim().is_empty());
    });
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(true) => {
            apply::confirm(sys)?;
            out!("Configuration kept.");
        }
        _ => {
            out!("\nRolling back…");
            // The daemon's watchdog may get there first; either way the result is the same.
            let state = apply::load_state(sys);
            if state.pending.is_some() {
                let out = apply::rollback(sys)?;
                out.log.iter().for_each(|l| out!("  {l}"));
                out!("Rolled back.");
            } else {
                out!("Already rolled back.");
            }
        }
    }
    Ok(())
}

/// A span of seconds in the largest unit that fits: `45 s`, `3 h`, `12 d`.
/// One drive as `lignite drives` prints it.
fn drive_line(v: &drives::Volume) -> String {
    use drives::State;
    let size = match v.size {
        n if n >= 1_000_000_000_000 => format!("{:.1} TB", n as f64 / 1e12),
        n if n >= 1_000_000_000 => format!("{:.0} GB", n as f64 / 1e9),
        n => format!("{:.0} MB", n as f64 / 1e6),
    };
    let encryption = match (&v.encryption, v.unlocked) {
        (Some(kind), true) => format!("{kind}, unlocked"),
        (Some(kind), false) => format!("{kind}, locked"),
        (None, _) => "not encrypted".into(),
    };
    let state = match v.state {
        State::Mounted => format!("mounted at {}", v.mountpoint.as_deref().unwrap_or("?")),
        State::Ready | State::Locked => match &v.remembered {
            Some(r) => format!("not mounted (last at {})", r.path),
            None => "not mounted".into(),
        },
        State::Stopped | State::Unsupported | State::Blank => v.note.clone().unwrap_or_default(),
    };
    let mut on: Vec<String> = v.disks.iter().map(|d| format!("{} {}", d.name, d.model).trim().to_string()).collect();
    on.dedup();
    let raid = v.raid.as_deref().map(|r| format!("{r}, ")).unwrap_or_default();
    format!("{:<24} {:>8}  {:<18} {:<8} {state}  [{raid}{}]", v.device, size, encryption, v.filesystem.as_deref().unwrap_or("-"), on.join(" + "))
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s"),
        120..=7199 => format!("{} min", seconds / 60),
        7200..=172_799 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86400),
    }
}
