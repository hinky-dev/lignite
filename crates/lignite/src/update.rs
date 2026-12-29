//! Updating Lignite itself.
//!
//! An update replaces one file, the `lignite` binary (the web console is
//! inside it). Before anything is replaced the new binary has to pass three
//! checks: its SHA-256 matches the release's `SHA256SUMS`, it runs on this
//! machine and reports the expected version, and it accepts the router's
//! current configuration. The binary it replaces is kept beside it so
//! `lignite update --rollback` can put it back.
//!
//! The network does not depend on this binary staying up: nftables, dnsmasq
//! and the rest keep running while the management daemon restarts.

use crate::apply;
use crate::sys::Sys;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const DEFAULT_REPO: &str = "hinky-dev/lignite";
pub const BIN_PATH: &str = "/usr/local/bin/lignite";
pub const PREVIOUS_PATH: &str = "/usr/local/bin/lignite.previous";
/// Optional override of where releases come from, written by the installer.
pub const SOURCE_PATH: &str = "/etc/lignite/update.json";
const WORK_DIR: &str = "/var/lib/lignite/update";
const LOCK_PATH: &str = "/run/lignite/update.lock";
/// The release file for the kind of machine this program was built for: an
/// update always fetches the same kind it is replacing.
#[cfg(target_arch = "aarch64")]
const ARTIFACT: &str = "lignite-aarch64-linux.tar.gz";
#[cfg(not(target_arch = "aarch64"))]
const ARTIFACT: &str = "lignite-x86_64-linux.tar.gz";
const SUMS: &str = "SHA256SUMS";
const VERSION_FILE: &str = "VERSION";
const MAX_DOWNLOAD: &str = "104857600";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// `0.1.2` or `v0.1.2`. Anything else is rejected, so a version can be
    /// placed in a URL or a path without further checks.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        let mut parts = s.split('.').map(|p| if !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()) { p.parse::<u64>().ok() } else { None });
        let v = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(v)
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("crate version is MAJOR.MINOR.PATCH")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Where release files are fetched from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// Releases of a public GitHub repository (`owner/name`).
    GitHub(String),
    /// A plain HTTPS directory holding the newest release, e.g. CloudFront.
    BaseUrl(String),
    /// A local directory holding the release files, for offline updates.
    Dir(PathBuf),
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct SourceFile {
    repo: Option<String>,
    base_url: Option<String>,
}

fn valid_repo(s: &str) -> bool {
    let ok = |part: &str| !part.is_empty() && part.len() <= 100 && part != "." && part != ".." && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    matches!(s.split_once('/'), Some((owner, name)) if ok(owner) && ok(name))
}

fn valid_base_url(s: &str) -> bool {
    s.len() <= 300 && s.strip_prefix("https://").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'~' | b'%')))
}

impl Source {
    /// The release location this router was installed from.
    pub fn configured(sys: &Sys) -> Result<Self> {
        let Some(text) = sys.read(SOURCE_PATH) else { return Ok(Source::GitHub(DEFAULT_REPO.into())) };
        let file: SourceFile = serde_json::from_str(&text).with_context(|| format!("parsing {SOURCE_PATH}"))?;
        match (file.base_url, file.repo) {
            (Some(url), _) if valid_base_url(&url) => Ok(Source::BaseUrl(url.trim_end_matches('/').to_string())),
            (Some(_), _) => bail!("{SOURCE_PATH}: baseUrl must be an https:// URL"),
            (None, Some(repo)) if valid_repo(&repo) => Ok(Source::GitHub(repo)),
            (None, Some(_)) => bail!("{SOURCE_PATH}: repo must look like owner/name"),
            (None, None) => Ok(Source::GitHub(DEFAULT_REPO.into())),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Source::GitHub(repo) => format!("github.com/{repo}"),
            Source::BaseUrl(url) => url.clone(),
            Source::Dir(dir) => dir.display().to_string(),
        }
    }

    /// URL of a release file. `None` asks for the newest release.
    fn url(&self, version: Option<Version>, file: &str) -> Result<String> {
        Ok(match (self, version) {
            (Source::GitHub(repo), None) => format!("https://github.com/{repo}/releases/latest/download/{file}"),
            (Source::GitHub(repo), Some(v)) => format!("https://github.com/{repo}/releases/download/v{v}/{file}"),
            // A plain directory serves exactly one release; the version check
            // after download catches a mismatch.
            (Source::BaseUrl(base), _) => format!("{base}/{file}"),
            (Source::Dir(_), _) => bail!("a local directory has no URL"),
        })
    }

    /// Downloads one release file. Returns how many connections it took: a
    /// connection that is too slow is dropped for a new one (see `fetch`).
    fn fetch(&self, sys: &Sys, version: Option<Version>, file: &str, dest: &Path, max_secs: u32, retrying: &mut dyn FnMut(u32, &str)) -> Result<u32> {
        if let Source::Dir(dir) = self {
            fs::copy(dir.join(file), dest).with_context(|| format!("reading {} from {}", file, dir.display()))?;
            return Ok(1);
        }
        let url = self.url(version, file)?;
        let max = max_secs.to_string();
        let dest = dest.to_string_lossy();
        let args = ["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2", "--connect-timeout", "10", "--max-time", &max, "--max-filesize", MAX_DOWNLOAD, "-o", &dest];
        let fetched = crate::fetch::download(sys, &args, &url, retrying);
        if fetched.output.skipped {
            bail!("updates need the real system; this is a dry run");
        }
        if !fetched.output.ok {
            let tries = if fetched.attempts > 1 { format!(" after {} attempts", fetched.attempts) } else { String::new() };
            bail!("could not download {url}{tries}: {}", fetched.output.reason());
        }
        Ok(fetched.attempts)
    }
}

/// Held for the duration of an update so two cannot overlap.
struct Lock(#[allow(dead_code)] File);

fn lock(sys: &Sys) -> Result<Lock> {
    let path = sys.path(LOCK_PATH);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let file = File::create(&path)?;
    file.try_lock().map_err(|_| anyhow!("another update is already running"))?;
    Ok(Lock(file))
}

fn work_dir(sys: &Sys) -> Result<PathBuf> {
    let dir = sys.path(WORK_DIR);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// The newest version the release location offers.
pub fn latest(sys: &Sys, source: &Source) -> Result<Version> {
    let dir = sys.path(WORK_DIR).with_extension("check");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let file = dir.join(VERSION_FILE);
    let result = source.fetch(sys, None, VERSION_FILE, &file, 20, &mut |_, _| {}).and_then(|_| {
        let text = fs::read_to_string(&file)?;
        Version::parse(&text).ok_or_else(|| anyhow!("the release's VERSION file is not a version number"))
    });
    let _ = fs::remove_dir_all(&dir);
    result.with_context(|| format!("checking {} for the newest release", source.describe()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The checksum `SHA256SUMS` lists for `name` (`<hex>  <name>` lines).
pub fn listed_checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// Version a binary reports, i.e. the `X.Y.Z` of `lignite X.Y.Z`.
fn binary_version(sys: &Sys, path: &Path) -> Result<Version> {
    let out = sys.run(&path.to_string_lossy(), &["--version"]);
    if out.skipped {
        bail!("updates need the real system; this is a dry run");
    }
    if !out.ok {
        bail!("{} does not run on this machine: {}", path.display(), out.reason());
    }
    out.stdout.trim().strip_prefix("lignite ").and_then(Version::parse).ok_or_else(|| anyhow!("{} did not report a Lignite version", path.display()))
}

/// Copies `from` to `to` through a temporary file in `to`'s directory, so
/// `to` is always either the old file or the complete new one.
fn place(from: &Path, to: &Path) -> Result<()> {
    let tmp = to.with_extension("lignite-tmp");
    fs::copy(from, &tmp).with_context(|| format!("writing {}", tmp.display()))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
    File::open(&tmp)?.sync_all()?;
    fs::rename(&tmp, to).with_context(|| format!("replacing {}", to.display()))?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Installed {
    pub from: String,
    pub to: String,
    pub log: Vec<String>,
}

/// What an update is doing, for whoever is watching it.
pub enum Progress<'a> {
    /// A step has begun.
    Started(&'a str),
    /// A step is done; the text says what was achieved and how long it took.
    Finished(&'a str),
}

/// Collects the finished steps of an update, each with the time it took, and
/// tells the watcher as they start and finish.
struct Steps<'a> {
    log: Vec<String>,
    began: Instant,
    report: &'a mut dyn FnMut(Progress),
}

impl Steps<'_> {
    fn start(&mut self, what: &str) {
        self.began = Instant::now();
        (self.report)(Progress::Started(what));
    }

    /// Says more about the step in progress without restarting its clock.
    fn note(&mut self, what: &str) {
        (self.report)(Progress::Started(what));
    }

    fn done(&mut self, achieved: impl Into<String>) {
        let line = format!("{} ({})", achieved.into(), seconds(self.began.elapsed()));
        (self.report)(Progress::Finished(&line));
        self.log.push(line);
        self.began = Instant::now();
    }
}

/// `0.4 s`, `12.0 s`, `75 s`.
pub fn seconds(d: std::time::Duration) -> String {
    if d.as_secs() >= 60 { format!("{} s", d.as_secs()) } else { format!("{:.1} s", d.as_secs_f64()) }
}

/// Downloads, verifies and installs a release. `target` of `None` means the
/// newest one. Going to an older version needs `allow_downgrade`.
/// The caller restarts the daemon afterwards.
pub fn install(sys: &Sys, source: &Source, target: Option<Version>, allow_downgrade: bool, report: &mut dyn FnMut(Progress)) -> Result<Installed> {
    let _guard = lock(sys)?;
    if apply::load_state(sys).pending.is_some() {
        bail!("a configuration change is waiting for confirmation; confirm or roll it back before updating");
    }
    let current = Version::current();
    let mut steps = Steps { log: vec![], began: Instant::now(), report };
    let to = match target {
        Some(v) => v,
        None => {
            steps.start("looking up the newest release");
            let v = latest(sys, source)?;
            steps.done(format!("the newest release is {v}"));
            v
        }
    };
    if to == current {
        bail!("version {current} is already installed");
    }
    if to < current && !allow_downgrade {
        bail!("the release on offer ({to}) is older than the installed version ({current})");
    }
    let dir = work_dir(sys)?;
    let result = stage(sys, source, to, &dir, &mut steps).and_then(|new| {
        steps.start("installing");
        let bin = sys.path(BIN_PATH);
        if bin.exists() {
            place(&bin, &sys.path(PREVIOUS_PATH))?;
            steps.done(format!("kept version {current} as {PREVIOUS_PATH}"));
        }
        if let Some(parent) = bin.parent() {
            fs::create_dir_all(parent)?;
        }
        place(&new, &bin)?;
        steps.done(format!("installed version {to} as {BIN_PATH}"));
        Ok(())
    });
    let _ = fs::remove_dir_all(&dir);
    result?;
    Ok(Installed { from: current.to_string(), to: to.to_string(), log: steps.log })
}

/// Everything up to, but not including, touching the installed binary.
/// Returns the path of the verified new binary.
fn stage(sys: &Sys, source: &Source, to: Version, dir: &Path, steps: &mut Steps) -> Result<PathBuf> {
    let archive = dir.join(ARTIFACT);
    let sums = dir.join(SUMS);
    steps.start(&format!("downloading version {to}"));
    let mut attempts = 0;
    for (file, dest, max_secs) in [(ARTIFACT, &archive, 300), (SUMS, &sums, 60)] {
        attempts += source.fetch(sys, Some(to), file, dest, max_secs, &mut |n, _| steps.note(&format!("downloading version {to}: attempt {n}, on a new connection, because the last one was too slow or broke off")))? - 1;
    }
    let retried = match attempts {
        0 => String::new(),
        1 => ", after 1 connection that was too slow or broke off".into(),
        n => format!(", after {n} connections that were too slow or broke off"),
    };
    steps.done(format!("downloaded version {to} from {}{retried}", source.describe()));

    steps.start("verifying the checksum");
    let expected = listed_checksum(&fs::read_to_string(&sums)?, ARTIFACT).ok_or_else(|| anyhow!("the release's {SUMS} does not list {ARTIFACT}"))?;
    let actual = sha256_hex(&fs::read(&archive)?);
    if actual != expected {
        bail!("checksum mismatch for {ARTIFACT}: nothing was installed");
    }
    steps.done("checksum verified");

    steps.start("trying the new version");
    let unpacked = dir.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    let out = sys.run("tar", &["-xzf", &archive.to_string_lossy(), "-C", &unpacked.to_string_lossy(), "--no-same-owner", "--no-same-permissions", "lignite"]);
    let new = unpacked.join("lignite");
    // symlink_metadata: an archive must not be able to point us at another file.
    if !out.ok || !fs::symlink_metadata(&new).is_ok_and(|m| m.file_type().is_file()) {
        bail!("the release archive does not contain the lignite binary");
    }
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;

    let reported = binary_version(sys, &new)?;
    if reported != to {
        bail!("the downloaded binary is version {reported}, not {to}: nothing was installed");
    }
    steps.done(format!("new binary runs and reports version {reported}"));

    if sys.exists(apply::CONFIG_PATH) {
        steps.start("checking it against this router's configuration");
        let out = sys.run(&new.to_string_lossy(), &["--root", &sys.root.to_string_lossy(), "check"]);
        if !out.ok {
            bail!("version {to} does not accept this router's configuration ({}): nothing was installed", out.reason());
        }
        steps.done("new version accepts the current configuration");
    }
    Ok(new)
}

/// Version of the binary kept from before the last update, if there is one.
pub fn previous(sys: &Sys) -> Option<Version> {
    let path = sys.path(PREVIOUS_PATH);
    path.exists().then(|| binary_version(sys, &path).ok()).flatten()
}

/// Swaps the installed binary with the one kept from before the last update.
/// Running it again swaps them back.
pub fn rollback(sys: &Sys) -> Result<Installed> {
    let _guard = lock(sys)?;
    let (bin, prev) = (sys.path(BIN_PATH), sys.path(PREVIOUS_PATH));
    if !prev.exists() {
        bail!("there is no earlier version to return to");
    }
    let to = binary_version(sys, &prev)?;
    let from = binary_version(sys, &bin).map(|v| v.to_string()).unwrap_or_else(|_| "unknown".into());
    let aside = bin.with_extension("lignite-swap");
    fs::rename(&bin, &aside)?;
    fs::rename(&prev, &bin)?;
    fs::rename(&aside, &prev)?;
    Ok(Installed { log: vec![format!("installed version {to} as {BIN_PATH}"), format!("kept version {from} as {PREVIOUS_PATH}")], from, to: to.to_string() })
}

/// Restarts the management daemon so it runs the binary now on disk. Only
/// meaningful on the real system.
pub fn restart_daemon(sys: &Sys, block: bool) -> bool {
    if !sys.exec || sys.root != Path::new("/") {
        return false;
    }
    let args: &[&str] = if block { &["restart", "lignite.service"] } else { &["--no-block", "restart", "lignite.service"] };
    sys.run("systemctl", args).ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(Version::parse("0.1.2"), Some(Version(0, 1, 2)));
        assert_eq!(Version::parse("v10.20.30\n"), Some(Version(10, 20, 30)));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1..3", "-1.2.3", "1.2.3-rc1", "v", "1.2.3/../x", "1.2.3 4", "٠.1.2", "1234567.0.0"] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert!(Version(0, 2, 0) > Version(0, 1, 9) && Version(1, 0, 0) > Version(0, 99, 99));
        assert_eq!(Version(0, 1, 2).to_string(), "0.1.2");
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn checksums() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let sums = &format!("AA11  other.tar.gz\nba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  {ARTIFACT}\nffff  install.sh\n");
        assert_eq!(listed_checksum(sums, ARTIFACT).as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(listed_checksum(sums, "missing"), None);
        assert_eq!(listed_checksum(&format!("nothex  {ARTIFACT}\n"), ARTIFACT), None);
        // A name that merely ends with the artifact's name does not match.
        assert_eq!(listed_checksum(&sums.replace("  lignite-", "  evil-lignite-"), ARTIFACT), None);
    }

    #[test]
    fn sources_and_urls() {
        let dir = std::env::temp_dir().join(format!("lignite-update-src-{}", std::process::id()));
        let sys = Sys::new(Some(dir.clone()), false);
        assert_eq!(Source::configured(&sys).unwrap(), Source::GitHub(DEFAULT_REPO.into()));
        sys.write(SOURCE_PATH, r#"{"repo":"someone/fork"}"#, 0o644).unwrap();
        assert_eq!(Source::configured(&sys).unwrap(), Source::GitHub("someone/fork".into()));
        sys.write(SOURCE_PATH, r#"{"baseUrl":"https://d123.cloudfront.net/lignite/"}"#, 0o644).unwrap();
        assert_eq!(Source::configured(&sys).unwrap(), Source::BaseUrl("https://d123.cloudfront.net/lignite".into()));
        for bad in [r#"{"repo":"../../etc"}"#, r#"{"repo":"a/b/c"}"#, r#"{"baseUrl":"http://plain.example"}"#, r#"{"baseUrl":"https://x.example/a b"}"#, r#"{"baseUrl":"file:///etc"}"#] {
            sys.write(SOURCE_PATH, bad, 0o644).unwrap();
            assert!(Source::configured(&sys).is_err(), "{bad}");
        }
        let gh = Source::GitHub("hinky-dev/lignite".into());
        assert_eq!(gh.url(None, "VERSION").unwrap(), "https://github.com/hinky-dev/lignite/releases/latest/download/VERSION");
        assert_eq!(gh.url(Some(Version(0, 1, 2)), ARTIFACT).unwrap(), format!("https://github.com/hinky-dev/lignite/releases/download/v0.1.2/{ARTIFACT}"));
        assert_eq!(Source::BaseUrl("https://d.example/l".into()).url(Some(Version(0, 1, 2)), SUMS).unwrap(), "https://d.example/l/SHA256SUMS");
        let _ = std::fs::remove_dir_all(dir);
    }
}
