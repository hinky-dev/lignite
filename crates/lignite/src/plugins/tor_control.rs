//! Talking to the running Tor daemon over its control socket: how far it has
//! got in connecting, and asking it for fresh circuits. Tor itself, and the
//! firewall rules that send traffic into it, are configured by `lignite-core`.

use crate::sys::Sys;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Where Debian's tor package puts its control socket and login cookie, and
/// where Lignite has Arch's put them: (socket, cookie).
const DEBIAN: (&str, &str) = ("/run/tor/control", "/run/tor/control.authcookie");
pub const ARCH: (&str, &str) = ("/var/lib/tor/control", "/var/lib/tor/control.authcookie");

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The daemon answered on its control socket.
    pub running: bool,
    /// 0–100; Tor carries traffic once this reaches 100.
    pub bootstrap: u8,
    /// Tor's own words for what it is doing, e.g. "Done".
    pub summary: String,
    pub circuit_established: bool,
    pub version: Option<String>,
}

struct Control {
    reader: BufReader<UnixStream>,
}

impl Control {
    fn connect(sys: &Sys, arch: bool) -> Result<Self> {
        let (socket, cookie) = if arch { ARCH } else { DEBIAN };
        let stream = UnixStream::connect(sys.path(socket)).context("Tor's control socket is not there")?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let cookie = std::fs::read(sys.path(cookie)).context("reading Tor's control cookie")?;
        let hex: String = cookie.iter().map(|b| format!("{b:02x}")).collect();
        let mut control = Self { reader: BufReader::new(stream) };
        control.command(&format!("AUTHENTICATE {hex}"))?;
        Ok(control)
    }

    /// Sends one command and returns its reply lines without the status code.
    /// A reply ends with a line whose fourth character is a space.
    fn command(&mut self, command: &str) -> Result<Vec<String>> {
        self.reader.get_mut().write_all(format!("{command}\r\n").as_bytes())?;
        let mut lines = vec![];
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line)? == 0 {
                bail!("Tor closed the control connection");
            }
            let line = line.trim_end();
            if line.len() < 4 {
                bail!("unexpected reply from Tor");
            }
            let (code, rest) = line.split_at(3);
            if !code.starts_with('2') {
                bail!("Tor refused: {}", &rest[1..]);
            }
            lines.push(rest[1..].to_string());
            if rest.starts_with(' ') {
                return Ok(lines);
            }
        }
    }

    fn info(&mut self, key: &str) -> Result<String> {
        let prefix = format!("{key}=");
        self.command(&format!("GETINFO {key}"))?.into_iter().find_map(|l| l.strip_prefix(&prefix).map(str::to_string)).ok_or_else(|| anyhow!("Tor did not report {key}"))
    }
}

/// Pulls progress and summary out of e.g.
/// `NOTICE BOOTSTRAP PROGRESS=75 TAG=enough_dirinfo SUMMARY="Loaded enough directory info to build circuits"`.
pub fn parse_bootstrap(phase: &str) -> (u8, String) {
    let progress = phase.split_whitespace().find_map(|w| w.strip_prefix("PROGRESS=")).and_then(|p| p.parse::<u8>().ok()).unwrap_or(0).min(100);
    let summary = phase.split_once("SUMMARY=\"").and_then(|(_, rest)| rest.rsplit_once('"')).map(|(s, _)| s.to_string()).unwrap_or_default();
    (progress, summary)
}

pub fn status(sys: &Sys, arch: bool) -> Status {
    let Ok(mut control) = Control::connect(sys, arch) else { return Status { summary: "Tor is not running".into(), ..Status::default() } };
    let (bootstrap, summary) = control.info("status/bootstrap-phase").map(|p| parse_bootstrap(&p)).unwrap_or_default();
    Status {
        running: true,
        bootstrap,
        summary,
        circuit_established: control.info("status/circuit-established").is_ok_and(|v| v == "1"),
        version: control.info("version").ok(),
    }
}

/// Asks Tor to use fresh circuits for new connections, which usually means a
/// different exit address. Tor rate-limits this to about once every ten seconds.
pub fn new_identity(sys: &Sys, arch: bool) -> Result<()> {
    Control::connect(sys, arch)?.command("SIGNAL NEWNYM").map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_lines() {
        assert_eq!(parse_bootstrap(r#"NOTICE BOOTSTRAP PROGRESS=100 TAG=done SUMMARY="Done""#), (100, "Done".into()));
        assert_eq!(
            parse_bootstrap(r#"NOTICE BOOTSTRAP PROGRESS=75 TAG=enough_dirinfo SUMMARY="Loaded enough directory info to build circuits""#),
            (75, "Loaded enough directory info to build circuits".into())
        );
        assert_eq!(parse_bootstrap(r#"WARN BOOTSTRAP PROGRESS=14 TAG=handshake SUMMARY="Handshaking with a relay" WARNING="Connection refused" REASON=CONNECTREFUSED COUNT=3"#).0, 14);
        assert_eq!(parse_bootstrap("garbage"), (0, String::new()));
    }

    #[test]
    fn absent_daemon_is_reported_not_raised() {
        let dir = std::env::temp_dir().join(format!("lignite-tor-{}", std::process::id()));
        let sys = Sys::new(Some(dir), false);
        let s = status(&sys, false);
        assert!(!s.running && s.bootstrap == 0 && s.summary.contains("not running"));
        assert!(new_identity(&sys, true).is_err());
    }
}
