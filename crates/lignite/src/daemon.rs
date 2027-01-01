//! The management daemon: JSON API, embedded web console, captive-portal
//! listener and the background jobs (confirm-window watchdog, telemetry,
//! blocklist and IDS rule refresh).

use crate::apply::{self, Invalid};
use crate::sys::{now, Sys};
use crate::{auth, devices, dnsblock, identify, plugins, portal, s3, telemetry, update, vpn};
use anyhow::{Context, Result};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lignite_core::config::{Config, PORTAL_PORT};
use lignite_core::render::{self, Runtime};
use lignite_core::{has_errors, validate};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TLS_CERT: &str = "/etc/lignite/tls/cert.pem";
const TLS_KEY: &str = "/etc/lignite/tls/key.pem";
const SURICATA_RULES: &str = "/var/lib/suricata/rules/suricata.rules";

#[derive(rust_embed::RustEmbed)]
#[folder = "../../ui/dist"]
struct Assets;

pub struct App {
    pub sys: Sys,
    /// Demo mode: no login, invented telemetry, nothing outside `sys.root`.
    pub demo: bool,
    /// Plain-HTTP development listener: cookies cannot be marked Secure.
    pub insecure: bool,
    pub sessions: Mutex<auth::Sessions>,
    pub telemetry: Mutex<telemetry::Telemetry>,
    pub dns: Mutex<dnsblock::Stats>,
    pub portal_lock: Mutex<()>,
    /// Machines seen on the local networks, and when.
    pub devices: Mutex<devices::Tracker>,
    /// The sockets that hear what machines announce, while that is wanted.
    pub listening: Mutex<Option<identify::Listening>>,
    /// When a network was last scanned for machines.
    scanned: Mutex<u64>,
    /// The vendors of network cards, read from the OS's list when first needed.
    vendors: Mutex<Option<Arc<crate::oui::Vendors>>>,
    /// When every machine was last looked at for web pages.
    ports_checked: Mutex<u64>,
    /// Where the administrator has said the case's sockets are. Held while
    /// that is being changed; in demo mode it is the only copy.
    placements: Mutex<crate::chassis::Placements>,
    /// When the service started, and in demo mode what was "restarted" there and when.
    started: u64,
    demo_restarts: Mutex<std::collections::HashMap<String, u64>>,
    /// Held while a drive is being unlocked, mounted or unmounted, so two
    /// requests never work on drives at once. In demo mode it also holds the
    /// invented drives.
    drives: Mutex<crate::drives::Demo>,
    refreshing: Mutex<bool>,
    /// When releases were last checked, and the newest version found (or why not).
    update_check: Mutex<Option<(u64, Result<String, String>)>>,
    /// The step a running update is on, and when that step began.
    update_step: Mutex<Option<(String, std::time::Instant)>>,
    /// What the console's open pages are being kept up to date about.
    pub live: crate::live::Hub,
    /// The history of connections through the router, and what feeds it.
    pub traffic: crate::traffic::Traffic,
}

impl App {
    fn new(sys: Sys, demo: bool, insecure: bool) -> Arc<Self> {
        let tracker = if demo { devices::Tracker::default() } else { devices::Tracker::load(&sys) };
        Arc::new(App {
            sys,
            demo,
            insecure,
            sessions: Mutex::new(auth::Sessions::default()),
            telemetry: Mutex::new(telemetry::Telemetry::new(demo)),
            dns: Mutex::new(dnsblock::Stats::default()),
            portal_lock: Mutex::new(()),
            devices: Mutex::new(tracker),
            listening: Mutex::new(None),
            scanned: Mutex::new(0),
            vendors: Mutex::new(None),
            ports_checked: Mutex::new(0),
            placements: Mutex::new(Default::default()),
            started: now(),
            demo_restarts: Mutex::new(Default::default()),
            drives: Mutex::new(crate::drives::Demo::after_restart()),
            refreshing: Mutex::new(false),
            update_check: Mutex::new(None),
            update_step: Mutex::new(None),
            live: crate::live::Hub::default(),
            traffic: Default::default(),
        })
    }

    /// A demo-mode app on a scratch root, with nothing listening.
    #[cfg(test)]
    pub fn for_tests(sys: Sys) -> Arc<Self> {
        Self::new(sys, true, true)
    }

    /// Mounts one of the demo's invented drives.
    #[cfg(test)]
    pub fn demo_mount(&self, device: &str, destination: &str) {
        self.drives.lock().unwrap().mount(&crate::drives::MountRequest { device, destination: Some(destination), passphrase: None, read_only: None }).unwrap();
    }
}

pub struct Options {
    pub sys: Sys,
    pub demo: bool,
    /// Serve plain HTTP on this address instead of HTTPS (development only).
    pub http: Option<SocketAddr>,
    pub listen: Option<SocketAddr>,
}

// ---- errors ------------------------------------------------------------------

struct ApiError(StatusCode, Value);

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self(status, json!({ "error": message.into() }))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast_ref::<Invalid>() {
            Some(Invalid(issues)) => Self(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": "The configuration has errors.", "ok": false, "issues": issues })),
            None => Self::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        }
    }
}

type Api<T = Value> = Result<Json<T>, ApiError>;

/// Runs blocking work (files, external commands) off the async threads.
async fn blocking<T: Send + 'static>(app: &Arc<App>, f: impl FnOnce(&App) -> T + Send + 'static) -> Result<T, ApiError> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || f(&app)).await.map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("task failed: {e}")))
}

// ---- entry point ---------------------------------------------------------------

pub async fn run(opts: Options) -> Result<()> {
    let app = App::new(opts.sys, opts.demo, opts.http.is_some());

    startup(&app).await?;
    spawn_jobs(&app);

    let api = Router::new()
        .route("/api/session", get(session))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/config", get(get_config))
        .route("/api/validate", post(post_validate))
        .route("/api/preview", post(post_preview))
        .route("/api/apply", post(post_apply))
        .route("/api/confirm", post(post_confirm))
        .route("/api/rollback", post(post_rollback))
        .route("/api/status", get(get_status))
        .route("/api/history", get(get_history))
        .route("/api/interfaces", get(get_interfaces))
        .route("/api/firewall/counters", get(firewall_counters))
        .route("/api/firewall/ruleset", get(firewall_ruleset))
        .route("/api/dns/stats", get(dns_stats))
        .route("/api/dns/refresh", post(dns_refresh))
        .route("/api/ids/alerts", get(ids_alerts))
        .route("/api/vpn/status", get(vpn_status))
        .route("/api/vpn/keypair", post(vpn_keypair))
        .route("/api/portal/sessions", get(portal_sessions))
        .route("/api/portal/revoke", post(portal_revoke))
        .route("/api/update", get(get_update).post(post_update))
        .route("/api/update/rollback", post(post_update_rollback))
        .route("/api/update/progress", get(get_update_progress))
        .route("/api/system/power", post(post_power))
        .route("/api/system/accounts", get(get_accounts))
        .route("/api/system/services", get(get_services))
        .route("/api/system/services/restart", post(services_restart))
        .route("/api/drives/restart-users", post(drives_restart_users))
        .route("/api/system/ports", get(get_system_ports))
        .route("/api/system/ports/place", post(system_ports_place))
        .route("/api/s3/status", get(s3_status))
        .route("/api/ddns/status", get(ddns_status))
        .route("/api/ddns/secret", post(ddns_set_secret))
        .route("/api/ddns/secret/delete", post(ddns_delete_secret))
        .route("/api/ddns/refresh", post(ddns_refresh))
        .route("/api/wifi/status", get(wifi_status))
        .route("/api/wifi/passphrase", post(wifi_set_passphrase))
        .route("/api/wifi/passphrase/delete", post(wifi_delete_passphrase))
        .route("/api/media/status", get(media_status))
        .route("/api/samba/owners", get(share_owners))
        .route("/api/media/rescan", post(media_rescan))
        .route("/api/s3/credentials", post(s3_set_credentials))
        .route("/api/s3/credentials/delete", post(s3_delete_credentials))
        .route("/api/s3/test", post(s3_test))
        .route("/api/devices", get(get_devices))
        .route("/api/devices/wake", post(devices_wake))
        .route("/api/devices/scan", post(devices_scan))
        .route("/api/devices/forget", post(devices_forget))
        .route("/api/devices/kind", post(devices_kind))
        .route("/api/devices/ports", post(devices_ports))
        .route("/api/traffic", get(get_traffic))
        .route("/api/traffic/status", get(traffic_status))
        .route("/api/traffic/clear", post(traffic_clear))
        .route("/api/traffic/tables", post(traffic_tables))
        .route("/api/drives", get(get_drives))
        .route("/api/drives/mount", post(drives_mount))
        .route("/api/drives/unmount", post(drives_unmount))
        .route("/api/drives/arrays", post(drives_arrays))
        .route("/api/drives/leave", post(drives_leave))
        .route("/api/live", get(live_socket))
        .route("/api/plugins", get(get_plugins))
        .route("/api/plugins/status", get(plugin_statuses))
        .route("/api/plugins/resolve", post(plugins_resolve))
        .route("/api/plugins/{id}/status", get(plugin_status))
        .route("/api/plugins/{id}/actions/{name}", post(plugin_action))
        .fallback(static_asset)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app.clone());

    // The portal listener is always up; the firewall only opens it to portal
    // networks, and its handlers refuse everyone else.
    let portal_app = portal::router(app.clone());
    let portal_addr = SocketAddr::from(([if app.demo { 127 } else { 0 }, 0, 0, if app.demo { 1 } else { 0 }], PORTAL_PORT));
    tokio::spawn(async move {
        match tokio::net::TcpListener::bind(portal_addr).await {
            Ok(listener) => {
                if let Err(e) = axum::serve(listener, portal_app.into_make_service_with_connect_info::<SocketAddr>()).await {
                    err!("portal listener stopped: {e}");
                }
            }
            Err(e) => err!("portal listener could not bind {portal_addr}: {e}"),
        }
    });

    let service = api.into_make_service_with_connect_info::<SocketAddr>();
    if let Some(addr) = opts.http {
        err!("lignite: console on http://{addr} (development listener, no TLS)");
        let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("binding {addr}"))?;
        axum::serve(listener, service).await?;
    } else {
        let port = apply::load_config(&app.sys).map(|c| c.system.admin_port).unwrap_or(8443);
        let addr = opts.listen.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], port)));
        ensure_certificate(&app.sys)?;
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(app.sys.path(TLS_CERT), app.sys.path(TLS_KEY)).await.context("loading TLS certificate")?;
        err!("lignite: console on https://{addr}");
        axum_server::bind_rustls(addr, tls).serve(service).await?;
    }
    Ok(())
}

async fn startup(app: &Arc<App>) -> Result<()> {
    let task = app.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let sys = &task.sys;
        if task.demo && !sys.exists(apply::CONFIG_PATH) {
            // The demo shows a week of invented connections, so its switch for recording them is on.
            let mut demo = Config::demo();
            demo.traffic.enabled = true;
            // A share and a media folder on the demo's drive, so that mounting it shows what restarts.
            demo.samba.enabled = true;
            demo.samba.networks = vec!["LAN".into()];
            demo.samba.shares = serde_json::from_value(json!([
                { "name": "archive", "path": "/mnt/archive/shared", "comment": "", "readOnly": false, "guest": true, "users": [] },
                { "name": "household", "path": "/srv/household", "comment": "Papers and photos", "readOnly": false, "guest": false, "users": ["ada", "grace"] }
            ]))
            .unwrap_or_default();
            // The people who sign in to that second share are the People plugin's, so it is on.
            demo.plugins.insert(plugins::people::ID.into(), lignite_core::config::PluginState { enabled: true, settings: json!({}) });
            demo.media.enabled = true;
            demo.media.networks = vec!["LAN".into()];
            demo.media.folders = serde_json::from_value(json!([{ "path": "/mnt/archive/films", "kind": "video" }])).unwrap_or_default();
            apply::apply(sys, &demo, None).context("writing the demo configuration")?;
        }
        if !task.demo && !auth::password_is_set(sys) {
            err!("lignite: no console password is set; run `lignite passwd` to be able to sign in");
        }
        if !sys.exists(apply::CONFIG_PATH) {
            err!("lignite: no configuration yet; run `lignite init`");
            return Ok(());
        }
        // A confirm window may have run out while the daemon was down.
        if let Ok(Some(out)) = apply::rollback_if_expired(sys) {
            err!("lignite: rolled back to generation {} at startup", out.generation);
        } else if apply::load_state(sys).applied {
            // After a reboot only the boot ruleset is loaded; bring up the rest.
            let began = std::time::Instant::now();
            match apply::reactivate(sys) {
                Ok(log) => {
                    log.iter().for_each(|l| err!("lignite: {l}"));
                    err!("lignite: configuration re-activated in {}", update::seconds(began.elapsed()));
                }
                Err(e) => err!("lignite: could not re-activate the configuration: {e:#}"),
            }
        } else {
            err!("lignite: configuration is staged but not applied; review it in the console or run `lignite apply`");
        }
        Ok(())
    })
    .await?
}

fn ensure_certificate(sys: &Sys) -> Result<()> {
    if sys.exists(TLS_CERT) && sys.exists(TLS_KEY) {
        return Ok(());
    }
    let hostname = apply::load_config(sys).map(|c| c.system.hostname).unwrap_or_else(|_| "lignite".into());
    let names = vec![hostname.clone(), format!("{hostname}.lan"), "localhost".to_string()];
    let key = rcgen::generate_simple_self_signed(names).context("generating a self-signed certificate")?;
    sys.mkdir("/etc/lignite/tls", 0o700)?;
    sys.write(TLS_CERT, &key.cert.pem(), 0o644)?;
    sys.write(TLS_KEY, &key.signing_key.serialize_pem(), 0o600)?;
    err!("lignite: generated a self-signed certificate at {TLS_CERT}");
    Ok(())
}

fn spawn_jobs(app: &Arc<App>) {
    // Telemetry and DNS statistics.
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tick.tick().await;
            let a = a.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(cfg) = apply::load_config(&a.sys) else { return };
                if a.telemetry.lock().unwrap().sample(&a.sys, &cfg) {
                    // Another half minute of the last hour is complete.
                    a.live.poke("history");
                }
                let mut dns = a.dns.lock().unwrap();
                if a.demo {
                    demo_queries(&mut dns);
                } else {
                    dns.poll(&a.sys);
                }
                // There is a new traffic sample for whoever is watching.
                a.live.poke("status");
            })
            .await;
        }
    });

    // The history of connections: keeping the recorder in step with the
    // configuration, and its chores.
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let a = a.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(cfg) = apply::load_config(&a.sys) else { return };
                if a.demo {
                    crate::traffic::demo_tick(&a.traffic.state, &cfg, &telemetry::leases(&a.sys, &cfg, true));
                } else {
                    a.traffic.tick(&a.sys, &cfg);
                }
            })
            .await;
        }
    });

    // Machines on the local networks.
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(devices::TICK_SECS));
        loop {
            tick.tick().await;
            let b = a.clone();
            let listen_on = tokio::task::spawn_blocking(move || {
                let cfg = apply::load_config(&b.sys).ok()?;
                let leases = telemetry::leases(&b.sys, &cfg, b.demo);
                devices::tick(&b.sys, &cfg, &leases, b.demo, &b.devices);
                // Announcements are only listened for on a real router that was told to.
                (cfg.devices.identify && b.sys.exec && !b.demo).then(|| devices::local_zones(&cfg))
            })
            .await
            .ok()
            .flatten();
            identify::sync(&a, listen_on);
        }
    });

    // Confirm-window watchdog.
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            let a = a.clone();
            let _ = tokio::task::spawn_blocking(move || match apply::rollback_if_expired(&a.sys) {
                Ok(Some(out)) => err!("lignite: change not confirmed; now on generation {}", out.generation),
                Ok(None) => {}
                Err(e) => err!("lignite: automatic rollback failed: {e:#}"),
            })
            .await;
        }
    });

    // Housekeeping: blocklists, IDS rules, expired portal sessions.
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            let a = a.clone();
            let _ = tokio::task::spawn_blocking(move || housekeeping(&a)).await;
        }
    });
}

fn housekeeping(app: &App) {
    portal::prune(app);
    let Ok(cfg) = apply::load_config(&app.sys) else { return };
    if !apply::load_state(&app.sys).applied || app.demo {
        return;
    }
    if dnsblock::stale(&app.sys, &cfg) {
        refresh_blocklists(app, &cfg);
    }
    // Look for a newer Lignite once a day so the console can mention it.
    let checked = app.update_check.lock().unwrap().as_ref().map(|(t, _)| *t);
    if checked.is_none_or(|t| now().saturating_sub(t) > dnsblock::REFRESH_SECS) {
        check_for_update(app);
    }
    if cfg.ids.enabled {
        let age = std::fs::metadata(app.sys.path(SURICATA_RULES)).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_none_or(|a| a > Duration::from_secs(dnsblock::REFRESH_SECS)) {
            // suricata-update reloads the running engine's rules itself.
            let out = app.sys.run("suricata-update", &["--no-test"]);
            if !out.ok {
                err!("lignite: suricata-update failed: {}", out.reason());
            }
        }
    }
}

/// One refresh at a time; a second caller gets the stored result.
fn refresh_blocklists(app: &App, cfg: &Config) -> dnsblock::Meta {
    {
        let mut busy = app.refreshing.lock().unwrap();
        if *busy {
            return dnsblock::meta(&app.sys);
        }
        *busy = true;
    }
    let meta = dnsblock::refresh(&app.sys, cfg);
    *app.refreshing.lock().unwrap() = false;
    meta
}

fn demo_queries(stats: &mut dnsblock::Stats) {
    use rand::seq::SliceRandom;
    let mut rng = rand::thread_rng();
    let clients = ["192.168.10.30", "192.168.10.101", "192.168.20.100", "192.168.30.100"];
    let good = ["debian.org", "example.com", "time.cloudflare.com", "wikipedia.org", "github.com"];
    let bad = ["ads.example-tracker.net", "telemetry.smart-tv.example", "pixel.adnetwork.example"];
    let (c, t) = (clients.choose(&mut rng).unwrap(), now());
    if rand::Rng::gen_bool(&mut rng, 0.25) {
        let d = bad.choose(&mut rng).unwrap();
        stats.feed(&format!("demo dnsmasq[1]: query[A] {d} from {c}"), t);
        stats.feed(&format!("demo dnsmasq[1]: config {d} is NXDOMAIN"), t);
    } else {
        stats.feed(&format!("demo dnsmasq[1]: query[A] {} from {c}", good.choose(&mut rng).unwrap()), t);
    }
}

// ---- request guard ---------------------------------------------------------------

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).and_then(auth::token_from_cookie)
}

fn authenticated(app: &App, headers: &HeaderMap) -> bool {
    app.demo || session_token(headers).is_some_and(|t| app.sessions.lock().unwrap().valid(t))
}

async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");
    let mut response = if !is_api {
        next.run(req).await
    } else if req.method() != Method::GET && !req.headers().contains_key("x-lignite") {
        // Browsers cannot add this header to a cross-site form post.
        ApiError::new(StatusCode::FORBIDDEN, "missing X-Lignite header").into_response()
    } else if !matches!(path.as_str(), "/api/session" | "/api/login") && !authenticated(&app, req.headers()) {
        ApiError::new(StatusCode::UNAUTHORIZED, "unauthenticated").into_response()
    } else {
        let changes = req.method() != Method::GET;
        let response = next.run(req).await;
        if changes && response.status().is_success() {
            // What was just done shows on open pages at once, not at their next turn.
            for topic in topics_touched(&path) {
                app.live.poke(topic);
            }
        }
        response
    };
    let h = response.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
    );
    if is_api {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// The live topics a change made through `path` can alter.
fn topics_touched(path: &str) -> Vec<&'static str> {
    let groups: [(&str, &[&'static str]); 13] = [
        ("/api/system/services/", &["services"]),
        ("/api/traffic/", &["trafficStatus"]),
        ("/api/system/ports/", &["systemPorts"]),
        ("/api/drives/", &["drives", "shareOwners", "services"]),
        ("/api/devices/", &["devices"]),
        ("/api/portal/", &["portalSessions"]),
        ("/api/s3/", &["s3Status"]),
        ("/api/ddns/", &["ddnsStatus"]),
        ("/api/wifi/", &["wifiStatus", "services"]),
        ("/api/media/", &["mediaStatus"]),
        ("/api/plugins/", &["pluginStatus"]),
        ("/api/dns/", &["dnsStats"]),
        ("/api/vpn/", &["vpnStatus"]),
    ];
    match groups.iter().find(|(prefix, _)| path.starts_with(prefix)) {
        Some((_, topics)) => topics.to_vec(),
        // Applying, confirming and rolling back a configuration can change anything.
        None if matches!(path, "/api/apply" | "/api/confirm" | "/api/rollback") => crate::live::TOPICS.iter().map(|(name, _)| *name).collect(),
        None => vec![],
    }
}

/// The current value of a live topic: what the `GET` request of the same
/// name answers, or the status and message it fails with.
pub(crate) async fn topic(app: &Arc<App>, name: &str) -> Result<Value, (u16, String)> {
    let state = State(app.clone());
    let answer = match name {
        "status" => get_status(state).await,
        "history" => get_history(state).await,
        "interfaces" => get_interfaces(state).await,
        "counters" => firewall_counters(state).await,
        "dnsStats" => dns_stats(state).await,
        "alerts" => ids_alerts(state).await,
        "vpnStatus" => vpn_status(state).await,
        "portalSessions" => portal_sessions(state).await,
        "accounts" => Ok(get_accounts(state).await),
        "s3Status" => s3_status(state).await,
        "ddnsStatus" => ddns_status(state).await,
        "wifiStatus" => wifi_status(state).await,
        "mediaStatus" => media_status(state).await,
        "shareOwners" => share_owners(state).await,
        "devices" => get_devices(state).await,
        "plugins" => get_plugins(state).await,
        "pluginStatus" => plugin_statuses(state).await,
        "drives" => get_drives(state).await,
        "systemPorts" => get_system_ports(state).await,
        "services" => get_services(state).await,
        "trafficStatus" => traffic_status(state).await,
        "updateProgress" => Ok(get_update_progress(state).await),
        _ => Err(ApiError::new(StatusCode::NOT_FOUND, "There is no such topic.")),
    };
    answer.map(|Json(value)| value).map_err(|ApiError(status, body)| (status.as_u16(), body["error"].as_str().unwrap_or("The request failed.").to_string()))
}

/// Opens the console's live connection. Signed-in browsers only (the guard
/// has checked the session), and only from the console's own page.
async fn live_socket(State(app): State<Arc<App>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    if !crate::live::same_origin(text(header::ORIGIN), text(header::HOST)) {
        return ApiError::new(StatusCode::FORBIDDEN, "The live connection can only be opened from the console itself.").into_response();
    }
    let token = session_token(&headers).map(String::from);
    upgrade.on_upgrade(move |socket| crate::live::serve(app, socket, move |a: &App| a.demo || token.as_deref().is_some_and(|t| a.sessions.lock().unwrap().valid(t))))
}

async fn static_asset(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return ApiError::new(StatusCode::NOT_FOUND, "no such endpoint").into_response();
    }
    // Unknown paths get the app shell so client-side navigation survives a reload.
    let (name, file) = match Assets::get(path) {
        Some(f) if !path.is_empty() => (path, f),
        // A text file that is not there is not a page of the console: the notices only exist in a release build.
        _ if path.ends_with(".txt") => return (StatusCode::NOT_FOUND, "This build of Lignite does not carry that file. Releases do; scripts/third-party-notices.py generates the notices.").into_response(),
        _ => match Assets::get("index.html") {
            Some(f) => ("index.html", f),
            None => return (StatusCode::NOT_FOUND, "The web console was not built into this binary.").into_response(),
        },
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let cache = if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], file.data.into_owned()).into_response()
}

// ---- session ---------------------------------------------------------------------

async fn session(State(app): State<Arc<App>>, headers: HeaderMap) -> Api {
    let ok = authenticated(&app, &headers);
    let hostname = blocking(&app, |a| apply::load_config(&a.sys).map(|c| c.system.hostname).unwrap_or_else(|_| "lignite".into())).await?;
    Ok(Json(json!({ "authenticated": ok, "demo": app.demo, "version": env!("CARGO_PKG_VERSION"), "hostname": hostname })))
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

async fn login(State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Json(body): Json<Login>) -> Result<Response, ApiError> {
    let ip = peer.ip();
    if app.sessions.lock().unwrap().locked_out(ip) {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "Too many failed attempts. Try again in a few minutes."));
    }
    let good = blocking(&app, move |a| auth::verify(&a.sys, &body.password)).await?;
    let mut sessions = app.sessions.lock().unwrap();
    if !good {
        sessions.record_failure(ip);
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Wrong password."));
    }
    sessions.record_success(ip);
    let token = sessions.create();
    let cookie = format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}", auth::COOKIE, auth::SESSION_SECS, if app.insecure { "" } else { "; Secure" });
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response())
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        app.sessions.lock().unwrap().revoke(token);
    }
    let cookie = format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE);
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

// ---- configuration ----------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigBody {
    config: Config,
    confirm_seconds: Option<u64>,
}

async fn get_config(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let config = apply::load_config(&a.sys)?;
        let s = telemetry::apply_status(&a.sys);
        Ok(json!({ "config": config, "generation": s.generation, "applied": s.applied, "pendingConfirm": s.pending_confirm }))
    })
    .await?
    .map(Json)
}

async fn post_validate(State(app): State<Arc<App>>, Json(body): Json<ConfigBody>) -> Api {
    blocking(&app, move |a| json!({ "issues": validate(&plugins::resolve(&a.sys, &body.config)) })).await.map(Json)
}

async fn post_preview(State(app): State<Arc<App>>, Json(body): Json<ConfigBody>) -> Api {
    blocking(&app, move |a| {
        // A plugin that could not be asked is among the errors, so nothing
        // is ever previewed with part of it missing.
        let resolved = plugins::resolve(&a.sys, &body.config);
        let issues = validate(&resolved);
        if has_errors(&issues) {
            return json!({ "issues": issues, "files": [] });
        }
        let mut files = render::render(&resolved, &Runtime::default());
        files.sort_by(|x, y| x.path.cmp(&y.path));
        // Never show secrets that only exist on the router.
        json!({ "issues": issues, "files": files })
    })
    .await
    .map(Json)
}

async fn post_apply(State(app): State<Arc<App>>, Json(body): Json<ConfigBody>) -> Api {
    let secs = body.confirm_seconds.unwrap_or(apply::DEFAULT_CONFIRM_SECS).clamp(15, 600);
    let out = blocking(&app, move |a| {
        let out = apply::apply(&a.sys, &body.config, Some(secs))?;
        Ok::<_, anyhow::Error>((out, body.config))
    })
    .await??;
    let (outcome, cfg) = out;
    // Fetch blocklists in the background if this apply made them stale.
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        if !a.demo && dnsblock::stale(&a.sys, &cfg) {
            refresh_blocklists(&a, &cfg);
        }
    });
    Ok(Json(serde_json::to_value(outcome).map_err(anyhow::Error::from)?))
}

async fn post_confirm(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| apply::confirm(&a.sys)).await??;
    Ok(Json(json!({ "ok": true })))
}

async fn post_rollback(State(app): State<Arc<App>>) -> Api {
    let out = blocking(&app, |a| apply::rollback(&a.sys)).await??;
    Ok(Json(serde_json::to_value(out).map_err(anyhow::Error::from)?))
}

// ---- observed state ----------------------------------------------------------------

async fn get_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let status = telemetry::status(&a.sys, &plugins::resolve(&a.sys, &cfg), &a.telemetry.lock().unwrap());
        Ok(serde_json::to_value(status).map_err(anyhow::Error::from)?)
    })
    .await?
    .map(Json)
}

/// The last hour of traffic, load and memory, one point per half minute.
async fn get_history(State(app): State<Arc<App>>) -> Api {
    let points: Vec<telemetry::HourPoint> = app.telemetry.lock().unwrap().hour.points.iter().cloned().collect();
    Ok(Json(json!({ "stepSecs": telemetry::HOUR_STEP_SECS, "points": points })))
}

async fn get_interfaces(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| {
        let mut nics = if a.demo { vec![] } else { telemetry::physical_interfaces(&a.sys) };
        if a.demo {
            // The demo box has the two ports its sample networks use, plus an
            // onboard port, a second card nobody has assigned yet, and Wi-Fi.
            for (i, (name, driver, in_use)) in [("enp1s0f0", "ixgbe", true), ("enp1s0f1", "ixgbe", true), ("eno1", "e1000e", false), ("enp2s0f0np0", "i40e", false), ("enp2s0f1np1", "i40e", false), ("wlan0", "iwlwifi", false)].into_iter().enumerate() {
                nics.push(telemetry::Nic {
                    name: name.into(),
                    driver: Some(driver.into()),
                    mac: Some(format!("02:00:5e:10:00:{i:02x}")),
                    speed_mbps: in_use.then_some(10_000),
                    up: in_use,
                    enabled: in_use,
                    wireless: name.starts_with("wl"),
                });
            }
        }
        json!({ "interfaces": nics })
    })
    .await
    .map(Json)
}

async fn firewall_counters(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| {
        let out = a.sys.run("nft", &["-j", "list", "table", "inet", "lignite"]);
        json!({ "rules": telemetry::parse_counters(&out.stdout) })
    })
    .await
    .map(Json)
}

async fn firewall_ruleset(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| {
        let out = a.sys.run("nft", &["list", "table", "inet", "lignite"]);
        let text = if out.skipped {
            apply::load_config(&a.sys).ok().and_then(|c| plugins::complete(&a.sys, &c).ok().map(|r| render::live_ruleset(&r, &Runtime::default()))).unwrap_or_default()
        } else if out.ok {
            out.stdout
        } else {
            format!("# The Lignite table is not loaded: {}", out.reason())
        };
        json!({ "text": text })
    })
    .await
    .map(Json)
}

async fn dns_stats(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let meta = dnsblock::meta(&a.sys);
        let s = a.dns.lock().unwrap();
        let recent: Vec<_> = s.recent.iter().rev().take(100).collect();
        Ok(json!({
            "blocking": cfg.dns.blocking.enabled, "queryLog": cfg.dns.query_log,
            "listEntries": meta.entries, "total": s.total, "blocked": s.blocked,
            "topDomains": s.top_domains(), "topBlocked": s.top_blocked(), "topClients": s.top_clients(),
            "recent": recent, "lists": meta.lists,
        }))
    })
    .await?
    .map(Json)
}

async fn dns_refresh(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let meta = refresh_blocklists(a, &cfg);
        Ok(json!({ "ok": meta.lists.iter().all(|l| l.error.is_none()), "entries": meta.entries, "lists": meta.lists }))
    })
    .await?
    .map(Json)
}

async fn ids_alerts(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| {
        let cfg = apply::load_config(&a.sys).ok();
        let alerts = match (&cfg, a.demo) {
            (Some(cfg), true) => telemetry::demo_alerts(cfg),
            _ => telemetry::alerts(&a.sys, cfg.as_ref(), 100),
        };
        json!({ "alerts": alerts })
    })
    .await
    .map(Json)
}

async fn vpn_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!({ "tunnels": vpn::status(&a.sys, &cfg) }))
    })
    .await?
    .map(Json)
}

async fn vpn_keypair() -> Api<vpn::Keypair> {
    Ok(Json(vpn::keypair()))
}

async fn portal_sessions(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| json!({ "sessions": portal::sessions(&a.sys) })).await.map(Json)
}

#[derive(Deserialize)]
struct Revoke {
    address: String,
}

async fn portal_revoke(State(app): State<Arc<App>>, Json(body): Json<Revoke>) -> Api {
    let ip = lignite_core::net::parse_ipv4(&body.address).ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "address must be IPv4"))?;
    blocking(&app, move |a| portal::revoke(a, ip)).await?;
    Ok(Json(json!({ "ok": true })))
}

// ---- software update ---------------------------------------------------------------

const DEMO_LATEST: &str = "99.0.0";

/// Asks the release location for the newest version and remembers the answer.
fn check_for_update(app: &App) {
    let result = if app.demo {
        Ok(DEMO_LATEST.to_string())
    } else {
        update::Source::configured(&app.sys).and_then(|source| update::latest(&app.sys, &source)).map(|v| v.to_string()).map_err(|e| format!("{e:#}"))
    };
    *app.update_check.lock().unwrap() = Some((now(), result));
}

fn update_info(app: &App, refresh: bool) -> Value {
    if refresh || app.update_check.lock().unwrap().is_none() {
        check_for_update(app);
    }
    let (checked_at, result) = app.update_check.lock().unwrap().clone().unwrap_or((0, Err("not checked yet".into())));
    let current = update::Version::current();
    let latest = result.as_ref().ok().cloned();
    let available = latest.as_deref().and_then(update::Version::parse).is_some_and(|v| v > current);
    json!({
        "current": current.to_string(),
        "latest": latest,
        "updateAvailable": available,
        "checkedAt": checked_at,
        "error": result.err(),
        "previous": if app.demo { None } else { update::previous(&app.sys).map(|v| v.to_string()) },
        "source": update::Source::configured(&app.sys).map(|s| s.describe()).unwrap_or_else(|e| format!("{e:#}")),
    })
}

async fn get_update(State(app): State<Arc<App>>, uri: Uri) -> Api {
    let refresh = uri.query().is_some_and(|q| q.split('&').any(|p| p == "refresh" || p.starts_with("refresh=")));
    blocking(&app, move |a| update_info(a, refresh)).await.map(Json)
}

#[derive(Deserialize, Default)]
struct UpdateBody {
    /// Install this version instead of the newest; may be older.
    version: Option<String>,
}

/// Restarts the daemon shortly after the response has gone out.
fn restart_soon(app: &Arc<App>) -> bool {
    if app.demo || !app.sys.exec || app.sys.root != std::path::Path::new("/") {
        return false;
    }
    let a = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let _ = tokio::task::spawn_blocking(move || update::restart_daemon(&a.sys, false)).await;
    });
    true
}

fn update_response(app: &Arc<App>, done: update::Installed) -> Api {
    *app.update_check.lock().unwrap() = None;
    let restarting = restart_soon(app);
    Ok(Json(json!({ "ok": true, "from": done.from, "to": done.to, "log": done.log, "restarting": restarting })))
}

async fn post_update(State(app): State<Arc<App>>, body: Option<Json<UpdateBody>>) -> Api {
    let wanted = body.map(|Json(b)| b).unwrap_or_default().version;
    let target = match &wanted {
        Some(v) => Some(update::Version::parse(v).ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "version must look like 0.1.2"))?),
        None => None,
    };
    if app.demo {
        let to = target.map(|v| v.to_string()).unwrap_or_else(|| DEMO_LATEST.into());
        return Ok(Json(json!({ "ok": true, "from": update::Version::current().to_string(), "to": to, "log": ["Demo mode: nothing was downloaded or installed."], "restarting": false })));
    }
    let done = blocking(&app, move |a| {
        let began = std::time::Instant::now();
        err!("lignite: update: requested from the console");
        // Every step goes to the journal with the time it took, and the step
        // in progress is kept for the console to show while it waits.
        let result = update::Source::configured(&a.sys).and_then(|source| {
            update::install(&a.sys, &source, target, target.is_some(), &mut |p| match p {
                update::Progress::Started(step) => {
                    *a.update_step.lock().unwrap() = Some((step.to_string(), std::time::Instant::now()));
                    a.live.poke("updateProgress");
                }
                update::Progress::Finished(line) => err!("lignite: update: {line}"),
            })
        });
        let last = a.update_step.lock().unwrap().take();
        a.live.poke("updateProgress");
        match &result {
            Ok(done) => err!("lignite: update: version {} installed in {}", done.to, update::seconds(began.elapsed())),
            Err(e) => err!("lignite: update: failed after {}{}: {e:#}", update::seconds(began.elapsed()), last.map(|(step, since)| format!(", while {step} ({})", update::seconds(since.elapsed()))).unwrap_or_default()),
        }
        result
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::CONFLICT, format!("{e:#}")))?;
    update_response(&app, done)
}

/// What a running update is doing right now. `step` is null when none is.
async fn get_update_progress(State(app): State<Arc<App>>) -> Json<Value> {
    let step = app.update_step.lock().unwrap().clone();
    Json(match step {
        Some((step, since)) => json!({ "step": step, "seconds": since.elapsed().as_secs() }),
        None => json!({ "step": null, "seconds": 0 }),
    })
}

async fn post_update_rollback(State(app): State<Arc<App>>) -> Api {
    if app.demo {
        return Err(ApiError::new(StatusCode::CONFLICT, "There is no earlier version to return to in demo mode."));
    }
    let done = blocking(&app, |a| update::rollback(&a.sys)).await?.map_err(|e| ApiError::new(StatusCode::CONFLICT, format!("{e:#}")))?;
    update_response(&app, done)
}

// ---- power ------------------------------------------------------------------------

#[derive(Deserialize)]
struct PowerBody {
    /// `reboot` or `poweroff`.
    action: String,
}

/// The accounts a person can log in to over SSH: ordinary accounts with a
/// shell, then root. Read from the router's own account list.
async fn get_accounts(State(app): State<Arc<App>>) -> Json<Value> {
    if app.demo {
        return Json(json!({ "accounts": [{ "name": "admin", "uid": 1000 }, { "name": "root", "uid": 0 }] }));
    }
    Json(json!({ "accounts": login_accounts(&app.sys.read("/etc/passwd").unwrap_or_default()) }))
}

/// Parses `/etc/passwd` for accounts with a login shell: uid 1000 to 59999
/// (Debian's range for people), and root last.
fn login_accounts(passwd: &str) -> Vec<Value> {
    let mut accounts: Vec<(u32, &str)> = passwd
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let (name, uid, shell) = (*f.first()?, f.get(2)?.parse::<u32>().ok()?, *f.get(6)?);
            let can_log_in = !shell.ends_with("/nologin") && !shell.ends_with("/false") && !shell.is_empty();
            ((uid == 0 || (1000..60000).contains(&uid)) && can_log_in && lignite_core::sshkey::valid_account(name)).then_some((uid, name))
        })
        .collect();
    accounts.sort_by_key(|(uid, name)| (*uid == 0, name.to_string()));
    accounts.into_iter().map(|(uid, name)| json!({ "name": name, "uid": uid })).collect()
}

/// Answers a question about the history of connections: totals, a graph
/// over time, the busiest machines, countries, sites and companies, and the
/// newest single connections, all within the span and filters asked for.
async fn get_traffic(State(app): State<Arc<App>>, Query(question): Query<crate::traffic::Query>) -> Api {
    blocking(&app, move |a| {
        if !a.demo {
            // Connections still open are shown with their counts as of now.
            a.traffic.refresh_open(&a.sys);
        }
        let state = a.traffic.state.lock().unwrap();
        json!(state.ask(&question, now()))
    })
    .await
    .map(Json)
}

async fn traffic_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys).map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        let mut status = a.traffic.state.lock().unwrap().status(&cfg);
        if a.demo {
            status["enabled"] = json!(true);
        }
        Ok(status)
    })
    .await?
    .map(Json)
}

/// Forgets the whole history, in memory and on disk.
async fn traffic_clear(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| {
        let mut state = a.traffic.state.lock().unwrap();
        if a.demo {
            state.store.recs.clear();
        } else {
            state.store.clear(&a.sys);
        }
        json!({ "ok": true })
    })
    .await
    .map(Json)
}

/// Downloads the tables of countries and companies now.
async fn traffic_tables(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        if a.demo {
            return Ok(json!({ "ok": true }));
        }
        let meta = crate::traffic::geo::refresh(&a.sys);
        if let Some(problem) = &meta.error {
            a.traffic.state.lock().unwrap().geo.meta = meta.clone();
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, format!("The tables could not be downloaded: {problem}")));
        }
        let fresh = crate::traffic::geo::Geo::load(&a.sys);
        a.traffic.state.lock().unwrap().geo = fresh;
        Ok(json!({ "ok": true, "month": meta.month }))
    })
    .await?
    .map(Json)
}

/// The services Lignite runs on this router, with the state of each.
async fn get_services(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys).map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        let services = if a.demo {
            crate::services::demo(&lignite_core::plugin::Resolved::without_plugins(&cfg), a.started, &a.demo_restarts.lock().unwrap())
        } else {
            crate::services::list(&a.sys, &crate::plugins::resolve(&a.sys, &cfg))
        };
        Ok(json!({ "services": services }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct UnitBody {
    unit: String,
}

/// Restarts one of the services Lignite runs. Any other name is refused.
async fn services_restart(State(app): State<Arc<App>>, Json(body): Json<UnitBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys).map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        if a.demo {
            let resolved = lignite_core::plugin::Resolved::without_plugins(&cfg);
            let Some(service) = crate::services::in_use(&resolved).into_iter().find(|m| m.unit == body.unit) else {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "Lignite does not run a service of that name on this router."));
            };
            a.demo_restarts.lock().unwrap().insert(service.unit.clone(), now());
            let did = if service.how == crate::services::How::ReloadFirewall { "reloaded" } else { "restarted" };
            return Ok(json!({ "ok": true, "unit": service.unit, "done": format!("{} was {did} (in the demo, nothing really was).", service.name) }));
        }
        let resolved = crate::plugins::resolve(&a.sys, &cfg);
        match crate::services::restart(&a.sys, &resolved, &body.unit) {
            Ok(done) => Ok(json!({ "ok": true, "unit": body.unit, "done": done })),
            Err(problem) if problem.contains("does not run a service of that name") => Err(ApiError::new(StatusCode::BAD_REQUEST, problem)),
            Err(problem) => Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, problem)),
        }
    })
    .await?
    .map(Json)
}

/// Restarts the services that serve folders on a mounted drive.
async fn drives_restart_users(State(app): State<Arc<App>>, Json(body): Json<DriveName>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, message);
        let volumes = if a.demo { a.drives.lock().unwrap().list() } else { crate::drives::list(&a.sys, false)? };
        let at = volumes.iter().find(|v| v.device == body.device).ok_or_else(|| bad("No such drive is attached."))?.mountpoint.clone().ok_or_else(|| bad("It is not mounted."))?;
        let cfg = apply::load_config(&a.sys).map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        if a.demo {
            let users = crate::services::using(&lignite_core::plugin::Resolved::without_plugins(&cfg), &at);
            let mut noted = a.demo_restarts.lock().unwrap();
            let restarted: Vec<String> = users.into_iter().map(|u| { noted.insert(u.unit, now()); u.name }).collect();
            return Ok(json!({ "ok": true, "restarted": restarted, "problems": [] }));
        }
        let (restarted, problems) = crate::services::restart_using(&a.sys, &crate::plugins::resolve(&a.sys, &cfg), &at);
        if restarted.is_empty() && !problems.is_empty() {
            return Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, problems.join(" ")));
        }
        Ok(json!({ "ok": true, "restarted": restarted, "problems": problems }))
    })
    .await?
    .map(Json)
}

/// The sockets on the router's case, as they are now.
fn system_ports(a: &App) -> crate::chassis::Ports {
    if a.demo {
        crate::chassis::demo(&a.placements.lock().unwrap())
    } else {
        crate::chassis::read(&a.sys, &crate::chassis::Placements::load(&a.sys))
    }
}

async fn get_system_ports(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| json!({ "ports": system_ports(a), "panels": crate::chassis::PANELS })).await.map(Json)
}

#[derive(Deserialize)]
struct PlaceBody {
    id: String,
    /// The face of the case the socket is on, or nothing to forget it.
    #[serde(default)]
    panel: Option<String>,
}

/// Records which face of the case a socket is on.
async fn system_ports_place(State(app): State<Arc<App>>, Json(body): Json<PlaceBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, message);
        let panel = body.panel.as_deref().filter(|p| !p.is_empty());
        if panel.is_some_and(|p| !crate::chassis::PANELS.contains(&p)) {
            return Err(bad("A socket is on the front, back, left, right or top of the case."));
        }
        let ports = system_ports(a);
        if !ports.has(&body.id) {
            return Err(bad("This computer has no such socket."));
        }
        let mut held = a.placements.lock().unwrap();
        if a.demo {
            held.place(&ports.model, &body.id, panel);
        } else {
            let mut placed = crate::chassis::Placements::load(&a.sys);
            placed.place(&ports.model, &body.id, panel);
            placed.save(&a.sys).map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("could not save where the socket is: {e}")))?;
            *held = placed;
        }
        Ok(json!({ "ok": true, "id": body.id, "panel": panel }))
    })
    .await?
    .map(Json)
}

/// Restarts or powers off the whole machine, shortly after answering so the
/// console hears back first.
async fn post_power(State(app): State<Arc<App>>, Json(body): Json<PowerBody>) -> Api {
    let action = match body.action.as_str() {
        "reboot" => "reboot",
        "poweroff" => "poweroff",
        _ => return Err(ApiError::new(StatusCode::BAD_REQUEST, "action must be reboot or poweroff")),
    };
    // Only ever on the real system: never from demo mode or a scratch root.
    let scheduled = !app.demo && app.sys.exec && app.sys.root == std::path::Path::new("/");
    if scheduled {
        err!("lignite: {action} requested from the console");
        let a = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tokio::task::spawn_blocking(move || {
                let out = a.sys.run("systemctl", &["--no-block", action]);
                if !out.ok {
                    err!("lignite: {action} failed: {}", out.reason());
                }
            })
            .await;
        });
    }
    Ok(Json(json!({ "ok": true, "action": action, "scheduled": scheduled })))
}

// ---- devices ------------------------------------------------------------------------

/// Every machine known on the local networks. Asking also starts a minute of
/// checking on the quiet ones, so "online" is current while the list is open.
async fn get_devices(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let leases = telemetry::leases(&a.sys, &cfg, a.demo);
        let first_look = a.devices.lock().unwrap().watch(now());
        if first_look {
            devices::tick(&a.sys, &cfg, &leases, a.demo, &a.devices);
        }
        let (mut list, settled) = {
            let tracker = a.devices.lock().unwrap();
            (tracker.list(now(), &cfg, &leases), a.demo || tracker.settled(now()))
        };
        let vendors = vendors(a);
        for (i, d) in list.iter_mut().enumerate() {
            d.vendor = if a.demo { Some(["Synology", "Apple", "Samsung", "Dell", "Private address", "HP", "Google", "Amazon"][i % 8].to_string()) } else { vendors.lookup(&d.mac) };
            d.identify();
        }
        let kinds: Vec<&str> = identify::KINDS.iter().map(|k| k.as_str()).collect();
        Ok(json!({ "devices": list, "settled": settled, "vendorList": a.demo || vendors.len() > 0, "webPorts": devices::WEB_PORTS, "identify": cfg.devices.identify, "kinds": kinds }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct WakeBody {
    mac: String,
    #[serde(default)]
    network: Option<String>,
}

async fn devices_wake(State(app): State<Arc<App>>, Json(body): Json<WakeBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let bad = |e: anyhow::Error| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}"));
        let mac = devices::normalise_mac(&body.mac).ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "That is not the hardware (MAC) address of a machine."))?;
        let zones = devices::wake_zones(&cfg, &a.devices.lock().unwrap(), &mac, body.network.as_deref().filter(|n| !n.is_empty())).map_err(bad)?;
        let woken = devices::wake(&a.sys, &mac, &zones)?;
        if woken.sent {
            err!("lignite: wake signal for {} sent on {}", woken.mac, woken.networks.join(", "));
        }
        Ok(json!({ "ok": true, "mac": woken.mac, "networks": woken.networks, "sent": woken.sent }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct ScanBody {
    /// One network; every local network when absent.
    #[serde(default)]
    network: Option<String>,
}

/// Asks every address of a network (or of every local network small enough)
/// whether a machine is there, waits for the answers, and reports how many
/// machines are now known to be online there.
async fn devices_scan(State(app): State<Arc<App>>, Json(body): Json<ScanBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let bad = |message: String| ApiError::new(StatusCode::BAD_REQUEST, message);
        let wanted = body.network.as_deref().filter(|n| !n.is_empty());
        let plan = devices::scan_plan(&cfg, wanted).map_err(|e| bad(format!("{e:#}")))?;
        {
            let mut last = a.scanned.lock().unwrap();
            if now().saturating_sub(*last) < devices::SCAN_GAP_SECS {
                return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "A scan ran a moment ago. Try again in a few seconds."));
            }
            *last = now();
        }
        let mut asked = 0;
        for zone in &plan.zones {
            asked += devices::scan(&a.sys, zone).map_err(|e| bad(format!("{e:#}")))?;
        }
        // While looking: have the machines that announce themselves say what they are.
        if let Some(listening) = a.listening.lock().unwrap().as_ref() {
            listening.ask();
        }
        if a.sys.exec {
            std::thread::sleep(Duration::from_millis(1500));
        }
        let leases = telemetry::leases(&a.sys, &cfg, a.demo);
        a.devices.lock().unwrap().watch(now());
        devices::tick(&a.sys, &cfg, &leases, a.demo, &a.devices);
        let names: Vec<&str> = plan.zones.iter().map(|z| z.name.as_str()).collect();
        let online = a.devices.lock().unwrap().list(now(), &cfg, &leases).iter().filter(|d| d.online && d.zone.as_deref().is_some_and(|z| names.contains(&z))).count();
        Ok(json!({ "ok": true, "networks": names, "skipped": plan.skipped, "asked": asked, "online": online }))
    })
    .await?
    .map(Json)
}

/// The list of who makes which network cards. Read once it exists; looked
/// for again on each request until then, since the package can arrive later.
fn vendors(a: &App) -> Arc<crate::oui::Vendors> {
    let mut slot = a.vendors.lock().unwrap();
    if let Some(v) = slot.as_ref().filter(|v| v.len() > 0) {
        return v.clone();
    }
    let loaded = Arc::new(crate::oui::Vendors::load(&a.sys));
    *slot = Some(loaded.clone());
    loaded
}

#[derive(Deserialize, Default)]
struct PortsBody {
    /// One machine; every machine that is online when absent.
    #[serde(default)]
    mac: Option<String>,
}

/// Looks for web pages on machines: which of the common web ports accept a
/// connection from the router. The answer is in `/api/devices` afterwards.
async fn devices_ports(State(app): State<Arc<App>>, body: Option<Json<PortsBody>>) -> Api {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let mac = match body.mac.as_deref().filter(|m| !m.is_empty()) {
            Some(m) => Some(devices::normalise_mac(m).ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "That is not the hardware (MAC) address of a machine."))?),
            None => None,
        };
        if mac.is_none() {
            let mut last = a.ports_checked.lock().unwrap();
            if now().saturating_sub(*last) < devices::SCAN_GAP_SECS {
                return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "The router looked a moment ago. Try again in a few seconds."));
            }
            *last = now();
        }
        let leases = telemetry::leases(&a.sys, &cfg, a.demo);
        let checked = devices::check_ports(&a.sys, &cfg, &leases, a.demo, &a.devices, mac.as_deref());
        Ok(json!({ "ok": true, "checked": checked, "ports": devices::WEB_PORTS }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct ForgetBody {
    mac: String,
}

/// Drops a machine the router remembers. One that is still on the network
/// comes back the next time it is seen.
#[derive(Deserialize)]
struct KindBody {
    mac: String,
    /// One of the kinds `/api/devices` lists, or null to have it worked out again.
    kind: Option<String>,
}

/// Says what a machine is. That overrides whatever the router works out, until it is taken back.
async fn devices_kind(State(app): State<Arc<App>>, Json(body): Json<KindBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, message);
        let mac = devices::normalise_mac(&body.mac).ok_or_else(|| bad("That is not the hardware (MAC) address of a machine."))?;
        let kind = match body.kind.as_deref().filter(|k| !k.is_empty()) {
            Some(k) => Some(identify::Kind::parse(k).ok_or_else(|| bad("That is not a kind of device Lignite knows."))?),
            None => None,
        };
        let mut tracker = a.devices.lock().unwrap();
        tracker.set_label(&mac, kind);
        if !a.demo {
            tracker.save(&a.sys, now())?;
        }
        Ok(json!({ "ok": true, "mac": mac, "kind": kind.map(|k| k.as_str()) }))
    })
    .await?
    .map(Json)
}

async fn devices_forget(State(app): State<Arc<App>>, Json(body): Json<ForgetBody>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let mac = devices::normalise_mac(&body.mac).ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "That is not the hardware (MAC) address of a machine."))?;
        let mut tracker = a.devices.lock().unwrap();
        let forgotten = tracker.forget(&mac);
        if forgotten && !a.demo {
            tracker.save(&a.sys, now())?;
        }
        Ok(json!({ "ok": true, "forgotten": forgotten }))
    })
    .await?
    .map(Json)
}

// ---- tor ----------------------------------------------------------------------------

impl From<crate::drives::Problem> for ApiError {
    fn from(p: crate::drives::Problem) -> Self {
        use crate::drives::Problem;
        let (status, code) = match &p {
            Problem::NotFound(_) => (StatusCode::NOT_FOUND, "gone"),
            Problem::Refused(_) => (StatusCode::CONFLICT, "refused"),
            Problem::Passphrase(_) => (StatusCode::UNPROCESSABLE_ENTITY, "passphrase"),
            Problem::Failed(_) => (StatusCode::INTERNAL_SERVER_ERROR, "failed"),
        };
        Self(status, json!({ "error": p.message(), "code": code }))
    }
}

/// The drives attached to the router, besides its own.
async fn get_drives(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let volumes = if a.demo { a.drives.lock().unwrap().list() } else { crate::drives::list(&a.sys, false)? };
        // Beside each mounted drive: the services that serve folders on it.
        let cfg = apply::load_config(&a.sys).ok();
        let resolved = cfg.as_ref().map(|c| if a.demo { lignite_core::plugin::Resolved::without_plugins(c) } else { crate::plugins::resolve(&a.sys, c) });
        let volumes: Vec<Value> = volumes
            .iter()
            .map(|v| {
                let mut row = json!(v);
                let users = match (&resolved, &v.mountpoint) {
                    (Some(r), Some(at)) => crate::services::using(r, at),
                    _ => vec![],
                };
                row["users"] = json!(users);
                row
            })
            .collect();
        Ok(json!({ "volumes": volumes, "roots": crate::drives::ROOTS }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveMount {
    device: String,
    #[serde(default)]
    destination: Option<String>,
    /// Handed to `cryptsetup` and kept nowhere.
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    read_only: Option<bool>,
}

async fn drives_mount(State(app): State<Arc<App>>, Json(body): Json<DriveMount>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let req = crate::drives::MountRequest { device: &body.device, destination: body.destination.as_deref(), passphrase: body.passphrase.as_deref(), read_only: body.read_only };
        let mut demo = a.drives.lock().unwrap();
        let volume = if a.demo { demo.mount(&req)? } else { crate::drives::mount(&a.sys, false, &req)? };
        // A share on it that acts as its folder's owner can now see who that is,
        // and what serves folders on it starts afresh, to see the drive and not what was under it.
        let (mut restarted, mut problems) = (vec![], vec![]);
        if let Ok(cfg) = apply::load_config(&a.sys) {
            let at = volume.mountpoint.clone().unwrap_or_default();
            if a.demo {
                let users = crate::services::using(&lignite_core::plugin::Resolved::without_plugins(&cfg), &at);
                let mut noted = a.demo_restarts.lock().unwrap();
                for user in users {
                    noted.insert(user.unit, now());
                    restarted.push(user.name);
                }
            } else if apply::load_state(&a.sys).applied {
                crate::shares::refresh(&a.sys, &cfg);
                (restarted, problems) = crate::services::restart_using(&a.sys, &crate::plugins::resolve(&a.sys, &cfg), &at);
            }
        }
        Ok(json!({ "ok": true, "volume": volume, "restarted": restarted, "problems": problems }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct DriveName {
    device: String,
}

async fn drives_unmount(State(app): State<Arc<App>>, Json(body): Json<DriveName>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let mut demo = a.drives.lock().unwrap();
        // A drive that File sharing or the media server has files open on is let go by stopping them for a moment.
        let (volume, stopped) = if a.demo {
            (demo.unmount(&body.device)?, vec![])
        } else {
            match apply::load_config(&a.sys) {
                Ok(cfg) => crate::services::unmount(&a.sys, &crate::plugins::resolve(&a.sys, &cfg), false, &body.device)?,
                Err(_) => (crate::drives::unmount(&a.sys, false, &body.device)?, vec![]),
            }
        };
        Ok(json!({ "ok": true, "volume": volume, "stopped": stopped }))
    })
    .await?
    .map(Json)
}

/// Leaves a drive unmounted without a reminder.
async fn drives_leave(State(app): State<Arc<App>>, Json(body): Json<DriveName>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let mut demo = a.drives.lock().unwrap();
        let volume = if a.demo { demo.leave(&body.device)? } else { crate::drives::leave(&a.sys, false, &body.device)? };
        Ok(json!({ "ok": true, "volume": volume }))
    })
    .await?
    .map(Json)
}

/// Starts software RAID arrays that are not running.
async fn drives_arrays(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let _one_at_a_time = a.drives.lock().unwrap();
        if !a.demo {
            crate::drives::start_arrays(&a.sys)?;
        }
        Ok(json!({ "ok": true }))
    })
    .await?
    .map(Json)
}

/// Every plugin this router knows about, and whether the applied
/// configuration has it switched on.
async fn get_plugins(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(plugins::list(&a.sys, &cfg))
    })
    .await?
    .map(Json)
}

/// What each switched-on plugin observes right now, by plugin. One that
/// cannot be asked has an `error` instead.
async fn plugin_statuses(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        let mut all = serde_json::Map::new();
        for plugin in plugins::discover(&a.sys) {
            let id = &plugin.manifest.id;
            if plugin.manifest.status_secs == 0 || !cfg.plugins.get(id).is_some_and(|p| p.enabled) {
                continue;
            }
            all.insert(id.clone(), plugins::status(&a.sys, &cfg, id, a.demo).unwrap_or_else(|e| json!({ "error": e })));
        }
        Ok(Value::Object(all))
    })
    .await?
    .map(Json)
}

async fn plugin_status(State(app): State<Arc<App>>, Path(id): Path<String>) -> Api {
    blocking(&app, move |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        plugins::status(&a.sys, &cfg, &id, a.demo).map_err(|e| ApiError::new(StatusCode::CONFLICT, e))
    })
    .await?
    .map(Json)
}

async fn plugin_action(State(app): State<Arc<App>>, Path((id, name)): Path<(String, String)>, body: Option<Json<Value>>) -> Api {
    let args = body.map(|Json(v)| v).unwrap_or(Value::Null);
    blocking(&app, move |a| -> Result<(), ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        plugins::action(&a.sys, &cfg, &id, &name, args, a.demo).map_err(|e| ApiError::new(StatusCode::CONFLICT, e))
    })
    .await??;
    Ok(Json(json!({ "ok": true })))
}

/// What the plugins change about a draft: the effects the core honours and
/// their firewall requests in words. The console shows these beside the
/// core's own settings, so it never has to know what any plugin does.
async fn plugins_resolve(State(app): State<Arc<App>>, Json(body): Json<ConfigBody>) -> Api {
    blocking(&app, move |a| plugins::summary(&plugins::resolve(&a.sys, &body.config))).await.map(Json)
}

// ---- S3-backed shares ---------------------------------------------------------------

async fn ddns_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!(crate::ddns::status(&a.sys, &cfg, a.demo)))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct DdnsSecret {
    id: String,
    #[serde(default)]
    secret: String,
}

/// Dynamic DNS as the router is running it, if it is: only then does a
/// change of stored secret need bringing into effect.
fn ddns_applied(app: &App) -> Option<lignite_core::config::Config> {
    let cfg = apply::load_config(&app.sys).ok()?;
    (apply::load_state(&app.sys).applied && !app.demo).then_some(cfg)
}

/// Stores the password or token for one account. It is never sent back.
async fn ddns_set_secret(State(app): State<Arc<App>>, Json(body): Json<DdnsSecret>) -> Api {
    let restarted = blocking(&app, move |a| -> anyhow::Result<bool> {
        if a.demo {
            anyhow::ensure!(lignite_core::net::valid_id(&body.id) && lignite_core::ddns::valid_secret(&body.secret), "that cannot be stored as a password or token");
            return Ok(false);
        }
        crate::ddns::set_secret(&a.sys, &body.id, &body.secret)?;
        Ok(ddns_applied(a).filter(|c| c.ddns.entries.iter().any(|e| e.id == body.id)).is_some_and(|c| crate::ddns::refresh(&a.sys, &c)))
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "restarted": restarted })))
}

async fn ddns_delete_secret(State(app): State<Arc<App>>, Json(body): Json<DdnsSecret>) -> Api {
    let removed = blocking(&app, move |a| -> anyhow::Result<bool> {
        if a.demo {
            return Ok(true);
        }
        let removed = crate::ddns::remove_secret(&a.sys, &body.id)?;
        if let Some(cfg) = ddns_applied(a).filter(|c| c.ddns.entries.iter().any(|e| e.id == body.id)) {
            crate::ddns::refresh(&a.sys, &cfg);
        }
        Ok(removed)
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

/// Has ddclient check every name now instead of at its next round.
async fn ddns_refresh(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        if a.demo {
            return Ok(json!({ "ok": true }));
        }
        let cfg = ddns_applied(a).filter(|c| c.ddns.enabled).ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "Dynamic DNS is switched off. Switch it on and apply first."))?;
        if !crate::ddns::refresh(&a.sys, &cfg) {
            return Err(ApiError::new(StatusCode::CONFLICT, "The updater did not start. It needs a password or token for at least one account; the system log has more."));
        }
        Ok(json!({ "ok": true }))
    })
    .await?
    .map(Json)
}

/// The radios of this machine, the access points it runs, and which of
/// them have a passphrase stored. Never the passphrases themselves.
async fn wifi_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!(crate::wifi::status(&a.sys, &cfg, a.demo)))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
struct WifiPassphrase {
    id: String,
    #[serde(default)]
    passphrase: String,
}

/// The configuration the router is running, if it is running one: only then
/// does a change of passphrase need bringing into effect.
fn wifi_applied(app: &App) -> Option<lignite_core::config::Config> {
    let cfg = apply::load_config(&app.sys).ok()?;
    (apply::load_state(&app.sys).applied && !app.demo).then_some(cfg)
}

/// Stores the passphrase of one access point. It is never sent back.
async fn wifi_set_passphrase(State(app): State<Arc<App>>, Json(body): Json<WifiPassphrase>) -> Api {
    let restarted = blocking(&app, move |a| -> anyhow::Result<bool> {
        if a.demo {
            anyhow::ensure!(lignite_core::net::valid_id(&body.id) && lignite_core::wifi::valid_passphrase(&body.passphrase), "a Wi-Fi passphrase is 8 to 63 characters, without accents or emoji, and with no space at either end");
            return Ok(false);
        }
        crate::wifi::set_passphrase(&a.sys, &body.id, &body.passphrase)?;
        Ok(wifi_applied(a).is_some_and(|c| crate::wifi::restart_for(&a.sys, &c, &body.id)))
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "restarted": restarted })))
}

async fn wifi_delete_passphrase(State(app): State<Arc<App>>, Json(body): Json<WifiPassphrase>) -> Api {
    let removed = blocking(&app, move |a| -> anyhow::Result<bool> {
        if a.demo {
            return Ok(true);
        }
        let removed = crate::wifi::remove_passphrase(&a.sys, &body.id)?;
        if let Some(cfg) = wifi_applied(a) {
            crate::wifi::restart_for(&a.sys, &cfg, &body.id);
        }
        Ok(removed)
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

async fn media_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!(crate::media::status(&a.sys, &cfg, a.demo)))
    })
    .await?
    .map(Json)
}

/// Who each share that acts as its folder's owner acts as.
async fn share_owners(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!({ "owners": crate::shares::status(&a.sys, &cfg, a.demo) }))
    })
    .await?
    .map(Json)
}

/// Has the media server go through its folders again.
async fn media_rescan(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        if a.demo {
            return Ok(json!({ "ok": true }));
        }
        if !apply::load_config(&a.sys)?.media.enabled {
            return Err(ApiError::new(StatusCode::CONFLICT, "The media server is switched off. Switch it on and apply first."));
        }
        crate::media::rescan(&a.sys).map_err(|e| ApiError::new(StatusCode::CONFLICT, e))?;
        Ok(json!({ "ok": true }))
    })
    .await?
    .map(Json)
}

async fn s3_status(State(app): State<Arc<App>>) -> Api {
    blocking(&app, |a| -> Result<Value, ApiError> {
        let cfg = apply::load_config(&a.sys)?;
        Ok(json!({ "shares": s3::status(&a.sys, &cfg, a.demo) }))
    })
    .await?
    .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct S3Credentials {
    share: String,
    access_key_id: String,
    secret_access_key: String,
}

/// Brings a stored-key change into effect for a share the applied
/// configuration already has: rewrite rclone's configuration and (re)mount.
/// Returns whether a mount was started.
fn s3_refresh(app: &App, share: &str) -> bool {
    let Ok(cfg) = apply::load_config(&app.sys) else { return false };
    let Some(found) = cfg.samba.shares.iter().find(|s| s.name == share && s.s3.is_some()) else { return false };
    if !cfg.samba.enabled || !apply::load_state(&app.sys).applied || s3::write_conf(&app.sys, &cfg).is_err() {
        return false;
    }
    let unit = found.mount_unit();
    if !app.sys.exists(&format!("{}/{unit}", lignite_core::render::UNIT_DIR)) {
        return false;
    }
    if s3::has_credentials(&app.sys, share) {
        let _ = app.sys.run("systemctl", &["enable", "--quiet", &unit]);
        let out = app.sys.run("systemctl", &["restart", &unit]);
        out.ok && !out.skipped
    } else {
        let _ = app.sys.run("systemctl", &["disable", "--quiet", "--now", &unit]);
        false
    }
}

async fn s3_set_credentials(State(app): State<Arc<App>>, Json(body): Json<S3Credentials>) -> Api {
    let mounted = blocking(&app, move |a| -> anyhow::Result<bool> {
        s3::set_credentials(&a.sys, &body.share, &body.access_key_id, &body.secret_access_key)?;
        Ok(s3_refresh(a, &body.share))
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "mounted": mounted })))
}

#[derive(Deserialize)]
struct S3Share {
    share: String,
}

async fn s3_delete_credentials(State(app): State<Arc<App>>, Json(body): Json<S3Share>) -> Api {
    let removed = blocking(&app, move |a| -> anyhow::Result<bool> {
        let removed = s3::remove_credentials(&a.sys, &body.share)?;
        s3_refresh(a, &body.share);
        Ok(removed)
    })
    .await?
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

#[derive(Deserialize)]
struct S3Test {
    /// The share as drafted in the console, so a bucket can be tried before it is applied.
    share: lignite_core::config::Share,
}

async fn s3_test(State(app): State<Arc<App>>, Json(body): Json<S3Test>) -> Api {
    if app.demo {
        let has_key = blocking(&app, move |a| s3::has_credentials(&a.sys, &body.share.name)).await?;
        return if has_key { Ok(Json(json!({ "ok": true, "message": "Demo mode: no connection was made." }))) } else { Err(ApiError::new(StatusCode::CONFLICT, "no access key is stored for this share yet")) };
    }
    let message = blocking(&app, move |a| s3::test_connection(&a.sys, &body.share)).await?.map_err(|e| ApiError::new(StatusCode::CONFLICT, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "message": message })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_accounts_a_person_can_log_in_to() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                      daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\n\
                      sshd:x:101:65534::/run/sshd:/usr/sbin/nologin\n\
                      zed:x:1001:1001:,,,:/home/zed:/bin/zsh\n\
                      ekeyser:x:1000:1000:,,,:/home/ekeyser:/bin/bash\n\
                      locked:x:1002:1002::/home/locked:/usr/sbin/nologin\n\
                      nothing:x:1003:1003::/home/nothing:/bin/false\n\
                      nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
                      Odd.Name:x:1004:1004::/home/odd:/bin/bash\n\
                      broken line\n";
        let names: Vec<String> = login_accounts(passwd).iter().map(|a| a["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["ekeyser", "zed", "root"], "people first, by name; root last; no service or locked accounts");
        assert!(login_accounts("").is_empty());
    }
}
