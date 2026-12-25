//! The only place Lignite touches the machine: files and external commands.
//!
//! `root` lets the whole program run against a scratch directory, and
//! `exec = false` turns every command into a logged no-op. Together they make
//! `lignite daemon --demo` and `lignite render` safe on a workstation.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct Sys {
    pub root: PathBuf,
    pub exec: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Output {
    pub ok: bool,
    /// The command was not run because `exec` is off.
    pub skipped: bool,
    pub stdout: String,
    pub stderr: String,
    /// The program's exit status, when it ran and ended by itself.
    pub code: Option<i32>,
}

impl Output {
    /// Last meaningful line of stderr (or stdout), for one-line reports.
    pub fn reason(&self) -> String {
        let text = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        text.trim().lines().last().unwrap_or("no output").to_string()
    }
}

impl Sys {
    pub fn new(root: Option<PathBuf>, exec: bool) -> Self {
        Self { root: root.unwrap_or_else(|| PathBuf::from("/")), exec }
    }

    pub fn path(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }

    pub fn read(&self, abs: &str) -> Option<String> {
        fs::read_to_string(self.path(abs)).ok()
    }

    pub fn exists(&self, abs: &str) -> bool {
        self.path(abs).exists()
    }

    /// Writes through a temporary file and rename, so readers never see half a
    /// file. Returns whether the content (or mode) actually changed.
    pub fn write(&self, abs: &str, content: &str, mode: u32) -> io::Result<bool> {
        let path = self.path(abs);
        let same_content = fs::read_to_string(&path).is_ok_and(|old| old == content);
        let same_mode = fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o7777 == mode);
        if same_content && same_mode {
            return Ok(false);
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = tmp_name(&path);
        {
            let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
            f.set_permissions(fs::Permissions::from_mode(mode))?;
            f.write_all(content.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(!same_content)
    }

    pub fn remove(&self, abs: &str) -> io::Result<bool> {
        match fs::remove_file(self.path(abs)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn mkdir(&self, abs: &str, mode: u32) -> io::Result<()> {
        let p = self.path(abs);
        fs::create_dir_all(&p)?;
        fs::set_permissions(&p, fs::Permissions::from_mode(mode))
    }

    /// File names (not paths) directly inside a directory.
    pub fn list(&self, abs: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.path(abs))
            .map(|d| d.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn run(&self, program: &str, args: &[&str]) -> Output {
        self.run_input(program, args, None)
    }

    pub fn run_input(&self, program: &str, args: &[&str], input: Option<&str>) -> Output {
        if !self.exec {
            return Output { ok: true, skipped: true, ..Output::default() };
        }
        let mut cmd = Command::new(program);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).env("LC_ALL", "C");
        cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Output { ok: false, skipped: false, stdout: String::new(), stderr: format!("{program}: {e}"), code: None },
        };
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            let _ = stdin.write_all(text.as_bytes());
        }
        match child.wait_with_output() {
            Ok(out) => Output {
                ok: out.status.success(),
                skipped: false,
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                code: out.status.code(),
            },
            Err(e) => Output { ok: false, skipped: false, stdout: String::new(), stderr: format!("{program}: {e}"), code: None },
        }
    }

    /// Whether a program is installed. Always false when commands are off.
    pub fn has(&self, program: &str) -> bool {
        self.exec
            && ["/usr/sbin", "/usr/bin", "/sbin", "/bin", "/usr/local/bin", "/usr/local/sbin"]
                .iter()
                .any(|d| Path::new(d).join(program).exists())
    }
}

fn tmp_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".lignite-tmp-{}", std::process::id()));
    path.with_file_name(name)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
