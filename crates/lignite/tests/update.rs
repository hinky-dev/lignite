//! End-to-end tests of `lignite update` against release directories on disk
//! (`--from DIR`), inside a scratch root. The "releases" contain a small
//! shell script standing in for the lignite binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The release file an update of this build asks for: the one for the kind of machine it was built for.
const ARTIFACT: &str = if cfg!(target_arch = "aarch64") { "lignite-aarch64-linux.tar.gz" } else { "lignite-x86_64-linux.tar.gz" };

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lignite-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        Scratch(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("root")
    }
    fn lignite(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lignite")).arg("--root").arg(self.root()).args(args).stdin(std::process::Stdio::null()).output().unwrap()
    }
    /// Builds a release directory. `reports` is the version the fake binary
    /// prints; `check_ok` is whether it accepts the configuration.
    fn release(&self, name: &str, version_file: &str, reports: &str, check_ok: bool) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(dir.join("stage")).unwrap();
        let script = format!("#!/bin/sh\ncase \"$*\" in\n  --version) echo \"lignite {reports}\" ;;\n  *check) exit {} ;;\nesac\n", if check_ok { 0 } else { 1 });
        std::fs::write(dir.join("stage/lignite"), script).unwrap();
        std::fs::write(dir.join("VERSION"), format!("{version_file}\n")).unwrap();
        let sh = format!("cd {0} && chmod 755 stage/lignite && tar -C stage -czf {ARTIFACT} lignite && sha256sum {ARTIFACT} > SHA256SUMS", dir.display());
        assert!(Command::new("sh").args(["-c", &sh]).status().unwrap().success());
        dir
    }
    fn installed_version(&self) -> String {
        let out = Command::new(self.root().join("usr/local/bin/lignite")).arg("--version").output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn arg(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Puts a stand-in for the currently installed binary in the scratch root.
fn install_fake_current(s: &Scratch) {
    let bin = s.root().join("usr/local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("lignite"), "#!/bin/sh\necho 'lignite 0.0.1'\n").unwrap();
    assert!(Command::new("chmod").args(["755", arg(&bin.join("lignite"))]).status().unwrap().success());
}

#[test]
fn update_installs_verifies_and_rolls_back() {
    let s = Scratch::new("flow");
    assert!(s.lignite(&["--dry-run", "init", "--wan", "eth0", "--lan", "eth1"]).status.success());
    install_fake_current(&s);
    let good = s.release("good", "9.9.9", "9.9.9", true);

    // --check reports without changing anything and needs no confirmation.
    let out = s.lignite(&["update", "--check", "--from", arg(&good)]);
    assert!(out.status.success() && text(&out).contains("Newest: 9.9.9") && text(&out).contains("update is available"), "{}", text(&out));
    assert_eq!(s.installed_version(), "lignite 0.0.1");

    // Without a terminal, installing needs --yes.
    let out = s.lignite(&["update", "--from", arg(&good)]);
    assert!(!out.status.success() && text(&out).contains("--yes"), "{}", text(&out));
    assert_eq!(s.installed_version(), "lignite 0.0.1");

    // The real thing: verified, installed, previous version kept.
    let out = s.lignite(&["update", "--yes", "--from", arg(&good)]);
    assert!(out.status.success(), "{}", text(&out));
    for line in ["checksum verified", "reports version 9.9.9", "accepts the current configuration", "kept version", "installed version 9.9.9"] {
        assert!(text(&out).contains(line), "missing {line:?} in:\n{}", text(&out));
    }
    assert_eq!(s.installed_version(), "lignite 9.9.9");
    assert!(s.root().join("usr/local/bin/lignite.previous").exists());
    assert!(!s.root().join("var/lib/lignite/update").exists(), "work directory is cleaned up");

    // Rolling back swaps the two binaries; doing it again swaps them back.
    let out = s.lignite(&["update", "--rollback", "--yes"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(s.installed_version(), "lignite 0.0.1");
    assert!(s.lignite(&["update", "--rollback", "--yes"]).status.success());
    assert_eq!(s.installed_version(), "lignite 9.9.9");
}

#[test]
fn bad_releases_are_refused_and_nothing_changes() {
    let s = Scratch::new("refuse");
    assert!(s.lignite(&["--dry-run", "init", "--wan", "eth0", "--lan", "eth1"]).status.success());
    install_fake_current(&s);

    // The archive was altered after SHA256SUMS was written.
    let tampered = s.release("tampered", "9.9.9", "9.9.9", true);
    let mut bytes = std::fs::read(tampered.join(ARTIFACT)).unwrap();
    bytes.push(0);
    std::fs::write(tampered.join(ARTIFACT), bytes).unwrap();
    // The binary inside is not the version the release claims.
    let mislabelled = s.release("mislabelled", "9.9.9", "9.9.8", true);
    // The new version rejects this router's configuration.
    let incompatible = s.release("incompatible", "9.9.9", "9.9.9", false);
    // SHA256SUMS does not mention the archive at all.
    let unlisted = s.release("unlisted", "9.9.9", "9.9.9", true);
    std::fs::write(unlisted.join("SHA256SUMS"), "00  something-else\n").unwrap();
    // VERSION is not a version.
    let garbage = s.release("garbage", "latest; rm -rf /", "9.9.9", true);

    for (dir, expect) in [(&tampered, "checksum mismatch"), (&mislabelled, "is version 9.9.8, not 9.9.9"), (&incompatible, "does not accept this router's configuration"), (&unlisted, "does not list"), (&garbage, "not a version number")] {
        let out = s.lignite(&["update", "--yes", "--from", arg(dir)]);
        assert!(!out.status.success() && text(&out).contains(expect), "expected {expect:?}, got:\n{}", text(&out));
        assert_eq!(s.installed_version(), "lignite 0.0.1", "binary must be untouched after: {expect}");
        assert!(!s.root().join("usr/local/bin/lignite.previous").exists());
    }

    // No rollback target exists yet.
    let out = s.lignite(&["update", "--rollback", "--yes"]);
    assert!(!out.status.success() && text(&out).contains("no earlier version"), "{}", text(&out));
}

#[test]
fn older_releases_need_an_explicit_version() {
    let s = Scratch::new("downgrade");
    install_fake_current(&s);
    let old = s.release("old", "0.0.1", "0.0.1", true);

    let out = s.lignite(&["update", "--yes", "--from", arg(&old)]);
    assert!(out.status.success() && text(&out).contains("older than the installed version"), "{}", text(&out));
    assert!(!s.root().join("usr/local/bin/lignite.previous").exists());

    let out = s.lignite(&["update", "--yes", "--version", "v0.0.1", "--from", arg(&old)]);
    assert!(out.status.success() && text(&out).contains("installed version 0.0.1"), "{}", text(&out));

    let out = s.lignite(&["update", "--yes", "--version", "newest", "--from", arg(&old)]);
    assert!(!out.status.success() && text(&out).contains("not a version"), "{}", text(&out));
}

/// A stand-in for curl, put first on the PATH: it serves the files of a
/// release directory, but fails the first `slow` requests for the archive the
/// way curl does when a transfer is under the speed floor (exit 28), or with
/// `code` every time. Each request is written to `calls` as "file floor".
fn fake_curl(s: &Scratch, release: &Path, slow: u32, code: Option<i32>) -> (PathBuf, PathBuf) {
    let dir = s.0.join("fakebin");
    std::fs::create_dir_all(&dir).unwrap();
    let calls = s.0.join("calls");
    let _ = std::fs::remove_file(&calls);
    let fail = code.map(|c| format!("[ \"$file\" = {ARTIFACT} ] && exit {c}\n")).unwrap_or_default();
    let script = format!(
        "#!/bin/sh\ndest=''; url=''; floor=''\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) dest=\"$2\"; shift ;; --speed-limit) floor=\"$2\"; shift ;; --) url=\"$2\"; shift ;; esac; shift; done\n\
         file=$(basename \"$url\")\necho \"$file $floor\" >> {calls}\nn=$(grep -c \"^$file \" {calls})\n\
         if [ \"$file\" = {ARTIFACT} ] && [ \"$n\" -le {slow} ]; then echo \"curl: (28) Operation too slow. Less than $floor bytes/sec transferred the last 6 seconds\" >&2; exit 28; fi\n\
         {fail}cp {release}/\"$file\" \"$dest\"\n",
        calls = calls.display(),
        release = release.display()
    );
    std::fs::write(dir.join("curl"), script).unwrap();
    assert!(Command::new("chmod").args(["755", arg(&dir.join("curl"))]).status().unwrap().success());
    (dir, calls)
}

fn update_with(s: &Scratch, bin_dir: &Path) -> Output {
    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap_or_default());
    Command::new(env!("CARGO_BIN_EXE_lignite")).arg("--root").arg(s.root()).args(["update", "--yes", "--no-restart"]).env("PATH", path).stdin(std::process::Stdio::null()).output().unwrap()
}

fn archive_floors(calls: &Path) -> Vec<String> {
    std::fs::read_to_string(calls).unwrap_or_default().lines().filter_map(|l| l.strip_prefix(&format!("{ARTIFACT} ")).map(str::to_string)).collect()
}

#[test]
fn a_slow_connection_is_dropped_for_a_new_one() {
    let s = Scratch::new("slow");
    assert!(s.lignite(&["--dry-run", "init", "--wan", "eth0", "--lan", "eth1"]).status.success());
    install_fake_current(&s);
    let release = s.release("net", "9.9.9", "9.9.9", true);
    std::fs::create_dir_all(s.root().join("etc/lignite")).unwrap();
    std::fs::write(s.root().join("etc/lignite/update.json"), r#"{"baseUrl":"https://releases.example.invalid/lignite"}"#).unwrap();

    // Two connections crawl; the third is fine. Every try used the quick rule.
    let (bin, calls) = fake_curl(&s, &release, 2, None);
    let out = update_with(&s, &bin);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("after 2 connections that were too slow or broke off"), "{}", text(&out));
    assert_eq!(archive_floors(&calls), ["100000", "100000", "100000"]);
    assert_eq!(s.installed_version(), "lignite 9.9.9");

    // Three crawl: the fourth and last try is the patient one, for lines that really are slow.
    install_fake_current(&s);
    let (bin, calls) = fake_curl(&s, &release, 3, None);
    let out = update_with(&s, &bin);
    assert!(out.status.success() && text(&out).contains("after 3 connections"), "{}", text(&out));
    assert_eq!(archive_floors(&calls), ["100000", "100000", "100000", "1024"]);
    assert_eq!(s.installed_version(), "lignite 9.9.9");

    // Every connection fails: it gives up after four, says so, and installs nothing.
    install_fake_current(&s);
    let (bin, calls) = fake_curl(&s, &release, 99, None);
    let out = update_with(&s, &bin);
    assert!(!out.status.success() && text(&out).contains("after 4 attempts") && text(&out).contains("too slow"), "{}", text(&out));
    assert_eq!(archive_floors(&calls).len(), 4);
    assert_eq!(s.installed_version(), "lignite 0.0.1");

    // The server saying no (curl's exit 22, e.g. a 404) is final: no second try.
    let (bin, calls) = fake_curl(&s, &release, 0, Some(22));
    let out = update_with(&s, &bin);
    assert!(!out.status.success() && !text(&out).contains("attempts"), "{}", text(&out));
    assert_eq!(archive_floors(&calls).len(), 1);
    assert_eq!(s.installed_version(), "lignite 0.0.1");
}
