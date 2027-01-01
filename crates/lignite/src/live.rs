//! Live data for the console, pushed over one WebSocket (`/api/live`).
//!
//! The console used to ask for everything it shows every few seconds. Now a
//! page says which topics it is showing and the router sends each one once,
//! then again only when it changes. A topic is the answer of one of the
//! `GET /api/...` requests, under the same name the console uses for it.
//!
//! Each topic that someone is watching has one task working it out, however
//! many browser tabs are open; nobody watching, nothing is worked out. What
//! wakes that task depends on where the data comes from:
//!   - drives, and the sockets on the router's case: the kernel's own
//!     events, relayed by `udevadm monitor`, so a drive or anything else
//!     appears when it is plugged in;
//!   - traffic: the daemon's existing sampling, which pokes the topic after
//!     each sample; an update's progress: each step, as it starts;
//!   - anything changed through the API: the request that changed it;
//!   - the rest (counters and the state of other services, which have no
//!     event to wait for): a timer, which only runs while a page showing the
//!     topic is open.
//!
//! From the console to the router:
//!   `{"watch": ["status", "drives"]}`   the topics now on screen, replacing the previous list
//!   `{"refresh": ["drives"]}`           work these out now and send them, changed or not
//! From the router to the console:
//!   `{"topic": "drives", "data": ...}`
//!   `{"topic": "drives", "error": "...", "status": 500}`
//!   `{"closed": "unauthenticated"}`     the session ended; the connection closes after it

use crate::daemon::{self, App};
use axum::extract::ws::{Message, WebSocket};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch, Notify};

/// Every topic, and how often it is worked out while someone watches it and
/// nothing else says it has changed.
pub const TOPICS: &[(&str, u64)] = &[
    // Poked after every traffic sample; the timer only covers a stalled sampler.
    ("status", 10),
    // Poked each time a half minute of it is complete.
    ("history", 60),
    ("interfaces", 10),
    ("counters", 5),
    ("dnsStats", 5),
    ("alerts", 5),
    ("vpnStatus", 5),
    ("portalSessions", 5),
    ("accounts", 60),
    ("s3Status", 5),
    ("ddnsStatus", 10),
    ("wifiStatus", 10),
    ("mediaStatus", 10),
    ("shareOwners", 10),
    ("devices", 5),
    ("plugins", 30),
    ("pluginStatus", 5),
    ("drives", 5),
    // The kernel says when something is plugged in or pulled out; a link
    // coming up on a network socket is not such an event, hence the timer.
    ("systemPorts", 5),
    ("trafficStatus", 5),
    ("services", 10),
    // Poked at every step of an update; the page counts the seconds itself.
    ("updateProgress", 10),
];
/// How often drives are looked at when the kernel is reporting changes: only
/// to catch what it does not report, such as an unmount typed over SSH.
const DRIVES_FALLBACK_SECS: u64 = 20;
/// A drive being plugged in is a burst of events; wait for it to finish.
const DRIVES_SETTLE: Duration = Duration::from_millis(400);
/// How often an open connection checks that its session is still valid.
const SESSION_CHECK: Duration = Duration::from_secs(20);
/// More than a page ever shows at once; a longer list is not the console's.
const MAX_WATCHED: usize = 32;

fn known(name: &str) -> Option<(&'static str, u64)> {
    TOPICS.iter().copied().find(|(n, _)| *n == name)
}

struct Topic {
    /// The last message worked out for this topic, ready to send.
    latest: watch::Sender<Option<Arc<str>>>,
    poke: Notify,
}

#[derive(Default)]
pub struct Hub {
    topics: Mutex<HashMap<&'static str, Arc<Topic>>>,
}

/// The message for a topic's current value.
fn message(name: &str, value: Result<serde_json::Value, (u16, String)>) -> Arc<str> {
    match value {
        Ok(data) => serde_json::json!({ "topic": name, "data": data }),
        Err((status, error)) => serde_json::json!({ "topic": name, "error": error, "status": status }),
    }
    .to_string()
    .into()
}

impl Hub {
    /// Says that a topic has probably changed. Does nothing when nobody is
    /// watching it.
    pub fn poke(&self, name: &str) {
        if let Some(topic) = self.topics.lock().unwrap().get(name) {
            topic.poke.notify_one();
        }
    }

    /// How many topics are being worked out now.
    #[cfg(test)]
    fn active(&self) -> usize {
        self.topics.lock().unwrap().len()
    }

    /// Starts following a topic. The first follower starts the task that
    /// works it out; the task ends when the last one has gone.
    fn subscribe(app: &Arc<App>, name: &'static str, every: u64) -> watch::Receiver<Option<Arc<str>>> {
        let mut topics = app.live.topics.lock().unwrap();
        if let Some(topic) = topics.get(name) {
            return topic.latest.subscribe();
        }
        let topic = Arc::new(Topic { latest: watch::channel(None).0, poke: Notify::new() });
        let follower = topic.latest.subscribe();
        topics.insert(name, topic.clone());
        tokio::spawn(produce(app.clone(), name, every, topic));
        follower
    }
}

/// Works a topic out whenever it is due or poked, and publishes the result
/// when it differs from the last one.
async fn produce(app: Arc<App>, name: &'static str, every: u64, topic: Arc<Topic>) {
    let events = match name {
        "drives" => KernelEvents::start(&app, &topic, &["block"]),
        "systemPorts" => KernelEvents::start(&app, &topic, &["usb", "net", "drm"]),
        _ => None,
    };
    let every = Duration::from_secs(if events.is_some() && name == "drives" { DRIVES_FALLBACK_SECS } else { every });
    loop {
        let text = message(name, daemon::topic(&app, name).await);
        topic.latest.send_if_modified(|latest| {
            let changed = latest.as_deref() != Some(&*text);
            if changed {
                *latest = Some(text);
            }
            changed
        });
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = topic.poke.notified() => {
                if events.is_some() {
                    tokio::time::sleep(DRIVES_SETTLE).await;
                }
            }
        }
        // Stop once nobody follows. Following starts under the same lock, so
        // a follower cannot arrive between the check and the removal.
        let finished = {
            let mut topics = app.live.topics.lock().unwrap();
            let unwatched = topic.latest.receiver_count() == 0;
            if unwatched {
                topics.remove(name);
            }
            unwatched
        };
        if finished {
            return;
        }
    }
}

/// The kernel's reports of hardware coming, going and changing (drives for
/// one topic, what is plugged into the case's sockets for another), for as
/// long as someone is looking at that topic.
struct KernelEvents(std::process::Child);

impl KernelEvents {
    fn start(app: &App, topic: &Arc<Topic>, subsystems: &[&str]) -> Option<Self> {
        if app.demo || !app.sys.exec {
            return None;
        }
        let mut child = std::process::Command::new("udevadm")
            .args(["monitor", "--udev"])
            .args(subsystems.iter().map(|s| format!("--subsystem-match={s}")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let lines = std::io::BufReader::new(child.stdout.take()?);
        let topic = topic.clone();
        std::thread::spawn(move || {
            // Ends when the monitor is stopped and its output closes.
            for line in lines.lines().map_while(Result::ok) {
                if line.starts_with("UDEV") {
                    topic.poke.notify_one();
                }
            }
        });
        Some(Self(child))
    }
}

impl Drop for KernelEvents {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    watch: Option<Vec<String>>,
    #[serde(default)]
    refresh: Vec<String>,
}

/// One topic a connection follows: the task passing its messages on.
struct Following(tokio::task::JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn follow(app: &Arc<App>, name: &'static str, every: u64, out: mpsc::Sender<Arc<str>>) -> Following {
    let mut latest = Hub::subscribe(app, name, every);
    Following(tokio::spawn(async move {
        loop {
            // A connection that joins a topic already being worked out gets
            // what is known at once.
            let text = latest.borrow_and_update().clone();
            if let Some(text) = text {
                if out.send(text).await.is_err() {
                    return;
                }
            }
            if latest.changed().await.is_err() {
                return;
            }
        }
    }))
}

/// Serves one console connection until it closes or its session ends.
/// `valid` says whether the session it was opened with still stands.
pub async fn serve(app: Arc<App>, mut socket: WebSocket, valid: impl Fn(&App) -> bool) {
    let (out, mut outgoing) = mpsc::channel::<Arc<str>>(16);
    let mut following: HashMap<&'static str, Following> = HashMap::new();
    let mut session = tokio::time::interval(SESSION_CHECK);
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                };
                let Ok(request) = serde_json::from_str::<Request>(text.as_str()) else { continue };
                if let Some(names) = request.watch {
                    let wanted: Vec<(&'static str, u64)> = names.iter().filter_map(|n| known(n)).take(MAX_WATCHED).collect();
                    following.retain(|name, _| wanted.iter().any(|(n, _)| n == name));
                    for (name, every) in wanted {
                        following.entry(name).or_insert_with(|| follow(&app, name, every, out.clone()));
                    }
                }
                for name in request.refresh.iter().filter_map(|n| known(n)).map(|(n, _)| n).take(MAX_WATCHED) {
                    // Answered to this connection whether or not anything
                    // changed, so the page that asked knows it is up to date;
                    // everyone else hears only if it did change.
                    let text = message(name, daemon::topic(&app, name).await);
                    if socket.send(Message::Text(text.as_ref().into())).await.is_err() {
                        return;
                    }
                    app.live.poke(name);
                }
            }
            Some(text) = outgoing.recv() => {
                if socket.send(Message::Text(text.as_ref().into())).await.is_err() {
                    break;
                }
            }
            _ = session.tick() => {
                if !valid(&app) {
                    let _ = socket.send(Message::Text(r#"{"closed":"unauthenticated"}"#.into())).await;
                    break;
                }
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

/// Whether a request to open the live connection comes from the console
/// itself. A browser sends the page's origin with it, and a page on another
/// site must not be able to open one with this browser's session.
pub fn same_origin(origin: Option<&str>, host: Option<&str>) -> bool {
    match (origin, host) {
        // Not a browser: there is no page to have come from.
        (None, _) => true,
        (Some(origin), Some(host)) => origin.split_once("://").is_some_and(|(scheme, authority)| matches!(scheme, "http" | "https") && authority.eq_ignore_ascii_case(host)),
        (Some(_), None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_carry_the_topic_and_either_data_or_an_error() {
        assert_eq!(&*message("drives", Ok(serde_json::json!({ "volumes": [] }))), r#"{"data":{"volumes":[]},"topic":"drives"}"#);
        assert_eq!(&*message("status", Err((500, "no configuration".into()))), r#"{"error":"no configuration","status":500,"topic":"status"}"#);
    }

    #[test]
    fn only_the_console_s_own_page_may_open_the_connection() {
        assert!(same_origin(Some("https://192.168.11.1"), Some("192.168.11.1")));
        assert!(same_origin(Some("https://router.lan:8443"), Some("router.lan:8443")));
        assert!(same_origin(Some("http://127.0.0.1:8497"), Some("127.0.0.1:8497")));
        assert!(same_origin(Some("https://Router.LAN"), Some("router.lan")));
        assert!(same_origin(None, Some("192.168.11.1")), "command-line clients send no origin");
        assert!(!same_origin(Some("https://evil.example"), Some("192.168.11.1")));
        assert!(!same_origin(Some("https://192.168.11.1.evil.example"), Some("192.168.11.1")));
        assert!(!same_origin(Some("https://192.168.11.1:8443"), Some("192.168.11.1")));
        assert!(!same_origin(Some("null"), Some("192.168.11.1")));
        assert!(!same_origin(Some("file://192.168.11.1"), Some("192.168.11.1")));
        assert!(!same_origin(Some("https://192.168.11.1"), None));
    }

    #[test]
    fn every_topic_is_named_once_and_requests_are_read_leniently() {
        let mut names: Vec<&str> = TOPICS.iter().map(|(n, _)| *n).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), TOPICS.len());
        assert_eq!(known("drives"), Some(("drives", 5)));
        assert_eq!(known("config"), None);
        let r: Request = serde_json::from_str(r#"{"watch":["status","nonsense"]}"#).unwrap();
        assert_eq!((r.watch, r.refresh.len()), (Some(vec!["status".to_string(), "nonsense".to_string()]), 0));
        let r: Request = serde_json::from_str(r#"{"refresh":["drives"],"extra":1}"#).unwrap();
        assert_eq!((r.watch, r.refresh), (None, vec!["drives".to_string()]));
        assert!(serde_json::from_str::<Request>("[1]").is_err());
    }

    #[test]
    fn a_topic_is_worked_out_only_while_someone_follows_it() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("lignite-live-{}", std::process::id()));
            let app = daemon::App::for_tests(crate::sys::Sys { root: dir.clone(), exec: false });
            assert_eq!(app.live.active(), 0);
            app.live.poke("drives");

            let mut first = Hub::subscribe(&app, "drives", 5);
            let mut second = Hub::subscribe(&app, "drives", 5);
            assert_eq!(app.live.active(), 1, "two followers share one task");
            first.changed().await.unwrap();
            let sent = first.borrow_and_update().clone().unwrap();
            assert!(sent.starts_with(r#"{"data":{"roots":["/mnt","/media","/srv"],"volumes":["#), "{sent}");
            assert_eq!(second.borrow_and_update().clone().unwrap(), sent);

            // The same answer again is not sent again, poked or not.
            app.live.poke("drives");
            tokio::time::sleep(Duration::from_secs(12)).await;
            assert!(!first.has_changed().unwrap() && !second.has_changed().unwrap());

            // A change is: the demo's drive list after a mount.
            app.demo_mount("/dev/sdd1", "/media/films");
            app.live.poke("drives");
            first.changed().await.unwrap();
            assert!(first.borrow_and_update().clone().unwrap().contains(r#""mountpoint":"/media/films""#));

            // With the last follower gone the task ends at its next turn.
            drop(first);
            drop(second);
            tokio::time::sleep(Duration::from_secs(6)).await;
            assert_eq!(app.live.active(), 0);

            // A later follower starts it again and is told the current state.
            let mut third = Hub::subscribe(&app, "drives", 5);
            third.changed().await.unwrap();
            assert!(third.borrow_and_update().clone().unwrap().contains("/media/films"));
            let _ = std::fs::remove_dir_all(dir);
        });
    }
}
