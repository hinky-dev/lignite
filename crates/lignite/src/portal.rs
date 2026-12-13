//! Captive portal for guest networks.
//!
//! Enforcement is nftables: forwarded traffic from a portal network is
//! rejected unless the source address is in the `portal_auth` set, and plain
//! HTTP is redirected here. This module only serves the splash page and
//! manages the members of that set.

use crate::apply::{self, PORTAL_SESSIONS_PATH};
use crate::daemon::App;
use crate::sys::{now, Sys};
use axum::extract::{ConnectInfo, Form, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use lignite_core::config::{Config, Zone, PORTAL_PORT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub address: String,
    pub seconds_left: u64,
}

fn stored(sys: &Sys) -> HashMap<String, u64> {
    sys.read(PORTAL_SESSIONS_PATH).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(sys: &Sys, sessions: &HashMap<String, u64>) {
    let _ = sys.write(PORTAL_SESSIONS_PATH, &serde_json::to_string(sessions).unwrap_or_default(), 0o600);
}

pub fn sessions(sys: &Sys) -> Vec<Session> {
    let mut list: Vec<Session> = apply::portal_sessions(sys).into_iter().map(|(ip, secs)| Session { address: ip.to_string(), seconds_left: secs }).collect();
    list.sort_by(|a, b| a.address.cmp(&b.address));
    list
}

/// Lets `ip` through for the configured session length.
pub fn grant(app: &App, cfg: &Config, ip: Ipv4Addr) {
    let secs = cfg.portal.session_minutes as u64 * 60;
    let _guard = app.portal_lock.lock();
    let mut all = stored(&app.sys);
    let t = now();
    all.retain(|_, expiry| *expiry > t);
    all.insert(ip.to_string(), t + secs);
    store(&app.sys, &all);
    // Re-adding does not refresh a timeout, so remove any old entry first.
    let element = format!("{{ {ip} }}");
    let _ = app.sys.run("nft", &["delete", "element", "inet", "lignite", "portal_auth", &element]);
    let timed = format!("{{ {ip} timeout {secs}s }}");
    let out = app.sys.run("nft", &["add", "element", "inet", "lignite", "portal_auth", &timed]);
    if !out.ok {
        eprintln!("portal: could not admit {ip}: {}", out.reason());
    }
}

pub fn revoke(app: &App, ip: Ipv4Addr) {
    let _guard = app.portal_lock.lock();
    let mut all = stored(&app.sys);
    all.remove(&ip.to_string());
    store(&app.sys, &all);
    let element = format!("{{ {ip} }}");
    let _ = app.sys.run("nft", &["delete", "element", "inet", "lignite", "portal_auth", &element]);
}

/// Drops expired sessions from the store (the kernel expires its own copy).
pub fn prune(app: &App) {
    let _guard = app.portal_lock.lock();
    let mut all = stored(&app.sys);
    let before = all.len();
    let t = now();
    all.retain(|_, expiry| *expiry > t);
    if all.len() != before {
        store(&app.sys, &all);
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new().route("/", get(splash)).route("/accept", post(accept)).fallback(elsewhere).with_state(app)
}

/// The portal network a client address belongs to, if any.
fn portal_zone(cfg: &Config, ip: Ipv4Addr) -> Option<Zone> {
    if !cfg.portal.enabled {
        return None;
    }
    cfg.zones().into_iter().find(|z| cfg.portal.networks.contains(&z.name) && z.cidr.is_some_and(|c| c.contains(ip)))
}

fn v4(addr: SocketAddr) -> Option<Ipv4Addr> {
    match addr.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(ip) => ip.to_ipv4_mapped(),
    }
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> Response {
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>
body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#101514;color:#e5eee8;font:16px/1.5 system-ui,sans-serif}}
main{{width:min(92vw,26rem);padding:2rem;background:#171f1d;border:1px solid #2a3733;border-radius:14px}}
h1{{margin:.2rem 0 1rem;font-size:1.5rem}}p{{color:#b4c2bb;white-space:pre-line}}small{{color:#7f8f88;letter-spacing:.08em}}
input{{box-sizing:border-box;width:100%;margin:.4rem 0 1rem;padding:.7rem;border-radius:8px;border:1px solid #34453f;background:#101514;color:inherit;font:inherit}}
button{{width:100%;padding:.8rem;border:0;border-radius:8px;background:#9bc588;color:#10201a;font:600 1rem system-ui;cursor:pointer}}
.err{{color:#e18477}}</style></head><body><main><small>◈ LIGNITE</small>{body}</main></body></html>"#
    );
    ([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response()
}

fn splash_page(cfg: &Config, error: Option<&str>) -> Response {
    let p = &cfg.portal;
    let code = if p.passphrase.is_some() { r#"<label>Access code<input name="code" type="password" autocomplete="off" required autofocus></label>"# } else { "" };
    let err = error.map(|e| format!(r#"<p class="err" role="alert">{}</p>"#, escape(e))).unwrap_or_default();
    page(&escape(&p.title), &format!(r#"<h1>{}</h1><p>{}</p>{err}<form method="post" action="/accept">{code}<button type="submit">Accept and connect</button></form>"#, escape(&p.title), escape(&p.message)))
}

async fn config(app: &Arc<App>) -> Option<Config> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || apply::load_config(&app.sys).ok()).await.ok().flatten()
}

async fn splash(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>) -> Response {
    let Some(cfg) = config(&app).await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    let Some(ip) = v4(addr).filter(|ip| portal_zone(&cfg, *ip).is_some()) else {
        return (StatusCode::NOT_FOUND, "This network does not use a sign-in page.").into_response();
    };
    if apply::portal_sessions(&app.sys).contains_key(&ip) {
        return page("Connected", "<h1>You're online.</h1><p>This device is already signed in.</p>");
    }
    splash_page(&cfg, None)
}

#[derive(Deserialize)]
struct Accept {
    #[serde(default)]
    code: String,
}

async fn accept(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Form(form): Form<Accept>) -> Response {
    let Some(cfg) = config(&app).await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    let Some(ip) = v4(addr).filter(|ip| portal_zone(&cfg, *ip).is_some()) else {
        return (StatusCode::FORBIDDEN, "This network does not use a sign-in page.").into_response();
    };
    if let Some(expected) = &cfg.portal.passphrase {
        if !constant_time_eq(expected.as_bytes(), form.code.as_bytes()) {
            // Slow down guessing.
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            return splash_page(&cfg, Some("That access code is not right."));
        }
    }
    let task_app = app.clone();
    let minutes = cfg.portal.session_minutes;
    let _ = tokio::task::spawn_blocking(move || grant(&task_app, &cfg, ip)).await;
    page("Connected", &format!("<h1>You're online.</h1><p>This device can use the network for the next {}.</p>", human_minutes(minutes)))
}

/// Anything else a not-yet-signed-in client asks for over HTTP lands here via
/// the firewall redirect; send it to the splash page on the router's address.
async fn elsewhere(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>) -> Response {
    let Some(cfg) = config(&app).await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    match v4(addr).and_then(|ip| portal_zone(&cfg, ip)).and_then(|z| z.cidr) {
        Some(c) => (StatusCode::FOUND, [(header::LOCATION, format!("http://{}:{PORTAL_PORT}/", c.addr)), (header::CACHE_CONTROL, "no-store".to_string())]).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn human_minutes(m: u32) -> String {
    match m {
        0..=119 => format!("{m} minutes"),
        120..=2879 => format!("{} hours", m / 60),
        _ => format!("{} days", m / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_portal_networks_see_the_portal() {
        let mut cfg = Config::demo();
        cfg.portal.enabled = true;
        cfg.portal.networks = vec!["Guest".into()];
        assert_eq!(portal_zone(&cfg, "192.168.20.77".parse().unwrap()).unwrap().name, "Guest");
        assert!(portal_zone(&cfg, "192.168.10.77".parse().unwrap()).is_none());
        cfg.portal.enabled = false;
        assert!(portal_zone(&cfg, "192.168.20.77".parse().unwrap()).is_none());
    }

    #[test]
    fn text_is_escaped_and_codes_compared_fully() {
        assert_eq!(escape("<script>\"x\"&'y'</script>"), "&lt;script&gt;&quot;x&quot;&amp;&#39;y&#39;&lt;/script&gt;");
        assert!(constant_time_eq(b"open sesame", b"open sesame"));
        assert!(!constant_time_eq(b"open sesame", b"open sesamf") && !constant_time_eq(b"a", b"ab"));
    }
}
