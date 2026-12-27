//! The console's live connection, against a running demo daemon: a real
//! WebSocket over a real socket.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

struct Daemon {
    child: Child,
    dir: std::path::PathBuf,
    port: u16,
}

impl Daemon {
    /// A demo daemon: invented data, no sign-in.
    fn start() -> Self {
        Self::launch(true, |_| {})
    }

    /// A daemon as a router runs it, on a scratch root: `prepare` gets the
    /// root before it starts, and a directory of stand-in programs is put
    /// first on its PATH.
    fn launch(demo: bool, prepare: impl FnOnce(&std::path::Path)) -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("lignite-live-test-{}-{port}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        prepare(&dir);
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let child = Command::new(env!("CARGO_BIN_EXE_lignite"))
            .env("PATH", path)
            .arg("--root")
            .arg(&dir)
            .arg("daemon")
            .args(if demo { vec!["--demo"] } else { vec![] })
            .args(["--http", &format!("127.0.0.1:{port}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let daemon = Self { child, dir, port };
        let started = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(started.elapsed() < Duration::from_secs(20), "the demo daemon did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        daemon
    }

    /// A plain HTTP request, as the console's pages make them.
    fn post(&self, path: &str, body: &str) -> String {
        self.post_as(path, body, "")
    }

    fn post_as(&self, path: &str, body: &str, cookie: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let cookie = if cookie.is_empty() { String::new() } else { format!("Cookie: {cookie}\r\n") };
        write!(stream, "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Lignite: 1\r\n{cookie}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", self.port, body.len()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    fn connect(&self, origin: Option<&str>) -> Result<Live, String> {
        self.connect_as(origin, "")
    }

    fn connect_as(&self, origin: Option<&str>, cookie: &str) -> Result<Live, String> {
        let mut request = format!("ws://127.0.0.1:{}/api/live", self.port).into_client_request().unwrap();
        if let Some(origin) = origin {
            request.headers_mut().insert("Origin", origin.parse().unwrap());
        }
        if !cookie.is_empty() {
            request.headers_mut().insert("Cookie", cookie.parse().unwrap());
        }
        let (socket, _) = tungstenite::connect(request).map_err(|e| e.to_string())?;
        match socket.get_ref() {
            MaybeTlsStream::Plain(stream) => stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap(),
            _ => unreachable!("the test listener is plain HTTP"),
        }
        Ok(Live(socket))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Live(WebSocket<MaybeTlsStream<TcpStream>>);

impl Live {
    fn say(&mut self, text: &str) {
        self.0.send(Message::Text(text.into())).unwrap();
    }

    /// The next message within `wait`, if one comes.
    fn next(&mut self, wait: Duration) -> Option<serde_json::Value> {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            match self.0.read() {
                Ok(Message::Text(text)) => return Some(serde_json::from_str(text.as_str()).unwrap()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => panic!("the live connection failed: {e}"),
            }
        }
        None
    }

    /// The next message about `topic` within `wait`, skipping others.
    fn about(&mut self, topic: &str, wait: Duration) -> Option<serde_json::Value> {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            match self.next(until.saturating_duration_since(Instant::now())) {
                Some(message) if message["topic"] == topic => return Some(message),
                Some(_) => {}
                None => return None,
            }
        }
        None
    }
}

const SOON: Duration = Duration::from_secs(5);

#[test]
fn the_router_tells_open_pages_what_changed() {
    let daemon = Daemon::start();
    let origin = format!("http://127.0.0.1:{}", daemon.port);
    let mut live = daemon.connect(Some(&origin)).unwrap();

    // Nothing is sent until a page says what it is showing.
    assert_eq!(live.next(Duration::from_millis(2500)), None);

    // Watching a topic sends it at once. A name that is not a topic is ignored.
    live.say(r#"{"watch":["drives","no-such-topic"]}"#);
    let drives = live.about("drives", SOON).expect("the drive list, on watching it");
    assert_eq!(drives["data"]["volumes"][1]["device"], "/dev/sdd1");
    assert_eq!(drives["data"]["volumes"][1]["state"], "ready");
    // And then nothing, for as long as nothing changes: this is the point.
    assert_eq!(live.next(Duration::from_secs(7)), None);

    // A change made through the ordinary API reaches the page unasked.
    let answer = daemon.post("/api/drives/mount", r#"{"device":"/dev/sdd1","destination":"/media/films"}"#);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let drives = live.about("drives", SOON).expect("the drive list, after a drive was mounted");
    assert_eq!(drives["data"]["volumes"][1]["state"], "mounted");
    assert_eq!(drives["data"]["volumes"][1]["mountpoint"], "/media/films");
    assert_eq!(live.next(Duration::from_secs(3)), None);

    // Asking for a topic again is answered even though nothing changed.
    live.say(r#"{"refresh":["drives"]}"#);
    assert_eq!(live.about("drives", SOON).expect("an answer to refresh")["data"]["volumes"][1]["mountpoint"], "/media/films");

    // A second page joining is told the current state straight away.
    let mut second = daemon.connect(Some(&origin)).unwrap();
    second.say(r#"{"watch":["drives"]}"#);
    assert_eq!(second.about("drives", SOON).expect("the drive list, for a second page")["data"]["volumes"][1]["state"], "mounted");

    // Traffic changes with every sample, so it keeps coming while watched...
    live.say(r#"{"watch":["status"]}"#);
    let first = live.about("status", SOON).expect("router status");
    assert!(first["data"]["system"]["version"].is_string(), "{first}");
    assert!(live.about("status", SOON).is_some(), "status keeps coming while it is watched");
    // ...the drive list, no longer watched by this page, does not...
    daemon.post("/api/drives/unmount", r#"{"device":"/dev/sdd1"}"#);
    assert_eq!(second.about("drives", SOON).expect("the other page still hears about drives")["data"]["volumes"][1]["state"], "ready");
    assert_eq!(live.about("drives", Duration::from_secs(3)), None);
    // ...and with nothing watched (a hidden tab), nothing is sent at all.
    live.say(r#"{"watch":[]}"#);
    let _ = live.next(Duration::from_millis(500));
    assert_eq!(live.next(Duration::from_secs(6)), None);

    // Something that is not a request is ignored, and the connection stays up.
    live.say("not json");
    live.say(r#"{"watch":["accounts"]}"#);
    assert_eq!(live.about("accounts", SOON).expect("accounts")["data"]["accounts"][0]["name"], "admin");
}

#[test]
fn a_page_from_another_site_cannot_open_the_connection() {
    let daemon = Daemon::start();
    let refused = daemon.connect(Some("https://evil.example")).err().expect("another site's page is refused");
    assert!(refused.contains("403"), "{refused}");
    assert!(daemon.connect(Some(&format!("http://127.0.0.1:{}", daemon.port + 1))).is_err(), "so is another port on this machine");
    // A client that is not a browser sends no origin; the session check still applies to it.
    assert!(daemon.connect(None).is_ok());
}

fn script(path: &std::path::Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn one_drive(name: &str, label: &str) -> String {
    format!(r#"{{"name":"{name}","path":"/dev/{name}","type":"disk","size":64000000000,"fstype":"ext4","label":"{label}","uuid":"{name}-id","mountpoints":[null],"tran":"usb","model":"Test Drive","hotplug":true}}"#)
}

/// Outside demo mode: the connection is for signed-in consoles only, ends
/// with the session, and hears of a drive when the kernel reports one, not
/// at the next turn of a timer.
#[test]
fn signed_in_consoles_hear_of_a_drive_as_it_is_plugged_in() {
    // Made up for this run, and only ever set on the scratch root.
    let password = format!("live-test-{}-{:x}", std::process::id(), std::time::UNIX_EPOCH.elapsed().unwrap().subsec_nanos());
    let daemon = Daemon::launch(false, |dir| {
        // Stand-ins for the two programs the drive list comes from: `lsblk`
        // prints whatever the test has put in a file, and `udevadm monitor`
        // reports an event whenever the test leaves a marker.
        let (list, plugged) = (dir.join("lsblk.json"), dir.join("plugged"));
        std::fs::write(&list, format!(r#"{{"blockdevices":[{}]}}"#, one_drive("sdy", "first"))).unwrap();
        script(&dir.join("bin/lsblk"), &format!("#!/bin/sh\ncat '{}'\n", list.display()));
        script(
            &dir.join("bin/udevadm"),
            &format!("#!/bin/sh\n[ \"$1\" = monitor ] || exit 0\necho 'monitor will print the received events for:'\n# Ends with the daemon that started it.\nwhile kill -0 $PPID 2>/dev/null; do\n  if [ -e '{0}' ]; then rm -f '{0}'; echo 'UDEV  [1.000000] add      /devices/test/block/sdz (block)'; fi\n  sleep 0.1\ndone\n", plugged.display()),
        );
        let mut set = Command::new(env!("CARGO_BIN_EXE_lignite")).arg("--root").arg(dir).args(["passwd", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        writeln!(set.stdin.take().unwrap(), "{password}").unwrap();
        assert!(set.wait().unwrap().success());
    });
    let origin = format!("http://127.0.0.1:{}", daemon.port);

    // Not signed in: no connection, with or without a made-up session.
    assert!(daemon.connect(Some(&origin)).err().expect("refused without a session").contains("401"));
    assert!(daemon.connect_as(Some(&origin), "lignite_session=0000").is_err());

    let answer = daemon.post("/api/login", &format!(r#"{{"password":"{password}"}}"#));
    let cookie = answer.lines().find_map(|l| l.strip_prefix("set-cookie: ").or_else(|| l.strip_prefix("Set-Cookie: "))).and_then(|c| c.split(';').next()).expect("a session cookie").to_string();
    // Signed in, but from another site's page: still refused.
    assert!(daemon.connect_as(Some("https://evil.example"), &cookie).err().unwrap().contains("403"));

    let mut live = daemon.connect_as(Some(&origin), &cookie).unwrap();
    live.say(r#"{"watch":["drives"]}"#);
    let drives = live.about("drives", SOON).expect("the drive list");
    assert_eq!(drives["data"]["volumes"].as_array().unwrap().len(), 1);
    assert_eq!(drives["data"]["volumes"][0]["name"], "first");

    // A second drive is plugged in: the kernel says so, and the page hears
    // well inside the 20 seconds the fallback timer would take.
    std::thread::sleep(Duration::from_secs(2));
    std::fs::write(daemon.dir.join("lsblk.json"), format!(r#"{{"blockdevices":[{},{}]}}"#, one_drive("sdy", "first"), one_drive("sdz", "second"))).unwrap();
    std::fs::write(daemon.dir.join("plugged"), "").unwrap();
    let asked = Instant::now();
    let drives = live.about("drives", Duration::from_secs(8)).expect("the drive list, when a drive is plugged in");
    assert_eq!(drives["data"]["volumes"][1]["name"], "second");
    assert!(asked.elapsed() < Duration::from_secs(5), "heard after {:?}", asked.elapsed());

    // Signing out ends the connection: the router says why, then closes it.
    assert!(daemon.post_as("/api/logout", "{}", &cookie).starts_with("HTTP/1.1 200"));
    let goodbye = live.next(Duration::from_secs(30)).expect("word that the session ended");
    assert_eq!(goodbye["closed"], "unauthenticated");
    assert!(daemon.connect_as(Some(&origin), &cookie).is_err(), "and the old session opens nothing");
}
