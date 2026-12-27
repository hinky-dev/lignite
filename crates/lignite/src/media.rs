//! The DLNA media server (MiniDLNA, from Debian's `minidlna` package).
//!
//! Lignite writes its settings and decides which networks may reach it; the
//! package does the rest. This module answers the questions the console has
//! about it: is it there, is it running, and can it read its folders.

use crate::sys::Sys;
use lignite_core::config::Config;
use lignite_core::render::MINIDLNA_UNIT;
use serde::Serialize;

pub const PROGRAM: &str = "minidlnad";
pub const PACKAGE: &str = "minidlna";
/// The account the package runs the server as. It has to be able to read
/// every folder it is pointed at.
pub const ACCOUNT: &str = "minidlna";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderState {
    Ok,
    /// There is no such directory on the router.
    Missing,
    /// It exists, and the media server's account may not read it.
    Unreadable,
    /// Not checked: the server is not installed yet, or the folder is in a
    /// place this service is deliberately kept out of.
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Folder {
    pub path: String,
    pub state: FolderState,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub installed: bool,
    pub active: bool,
    pub folders: Vec<Folder>,
}

pub fn folder_state(sys: &Sys, path: &str) -> FolderState {
    // The Lignite service cannot see home directories (ProtectHome), so what
    // it would say about a folder there would be wrong.
    if ["/home", "/root", "/run/user"].iter().any(|d| path == *d || path.starts_with(&format!("{d}/"))) {
        return FolderState::Unknown;
    }
    let real = sys.path(path);
    if !real.is_dir() {
        return FolderState::Missing;
    }
    if !sys.exec {
        return FolderState::Unknown;
    }
    let group = sys.run("id", &["-g", ACCOUNT]);
    if !group.ok {
        return FolderState::Unknown;
    }
    let real = real.to_string_lossy();
    // `setpriv`, not `runuser`: this is asked every few seconds while the
    // page is open, and `runuser` opens a login session each time, which
    // writes two lines to the system's log.
    if sys.run("setpriv", &["--reuid", ACCOUNT, "--regid", group.stdout.trim(), "--init-groups", "--", "test", "-r", &real, "-a", "-x", &real]).ok {
        FolderState::Ok
    } else {
        FolderState::Unreadable
    }
}

/// What to tell the person applying a configuration about a folder that the
/// server will not be able to serve.
pub fn folder_note(path: &str, state: FolderState) -> Option<String> {
    match state {
        FolderState::Missing => Some(format!("media folder {path} does not exist on the router, so there is nothing in it to play. Create it and put files in it; they are picked up as they arrive")),
        FolderState::Unreadable => Some(format!("media folder {path} cannot be read by the media server, which runs as the account {ACCOUNT}. On the router: chmod -R o+rX '{path}'")),
        FolderState::Ok | FolderState::Unknown => None,
    }
}

pub fn status(sys: &Sys, cfg: &Config, demo: bool) -> Status {
    if demo {
        return Status { installed: true, active: cfg.media.enabled, folders: cfg.media.folders.iter().map(|f| Folder { path: f.path.clone(), state: FolderState::Ok }).collect() };
    }
    Status {
        installed: sys.has(PROGRAM),
        active: sys.exec && sys.run("systemctl", &["is-active", "--quiet", MINIDLNA_UNIT]).ok,
        folders: cfg.media.folders.iter().map(|f| Folder { path: f.path.clone(), state: folder_state(sys, &f.path) }).collect(),
    }
}

/// Has the server go through its folders again. Debian starts it with `-r`,
/// so a restart is a rescan; the library it had is kept until then.
pub fn rescan(sys: &Sys) -> Result<(), String> {
    if !sys.has(PROGRAM) {
        return Err("The media server is not installed. Switch it on and apply first.".into());
    }
    let out = sys.run("systemctl", &["restart", MINIDLNA_UNIT]);
    if out.ok { Ok(()) } else { Err(format!("The media server did not restart: {}", out.reason())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong_with_a_folder() {
        let dir = std::env::temp_dir().join(format!("lignite-media-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("srv/media")).unwrap();
        let sys = Sys { root: dir.clone(), exec: false };
        assert_eq!(folder_state(&sys, "/srv/films"), FolderState::Missing);
        // Without running anything, a folder that exists is not vouched for.
        assert_eq!(folder_state(&sys, "/srv/media"), FolderState::Unknown);
        // Home directories are hidden from the service: say nothing instead of "missing".
        assert_eq!(folder_state(&sys, "/home/sam/Music"), FolderState::Unknown);
        assert!(folder_note("/srv/films", FolderState::Missing).unwrap().contains("/srv/films does not exist"));
        assert!(folder_note("/srv/media", FolderState::Unreadable).unwrap().contains("chmod -R o+rX '/srv/media'"));
        assert_eq!(folder_note("/srv/media", FolderState::Ok), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
