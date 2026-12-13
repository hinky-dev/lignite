//! `lignite status | head -1` must not end in a panic: when the reader of
//! stdout or stderr goes away, the command carries on quietly.

use std::process::{Command, Stdio};

/// Runs `lignite <args>` with stdout and stderr connected to pipes nobody
/// reads any more. The short sleep makes sure the pipes are closed before the
/// program writes its first line.
fn run_with_closed_output(root: &std::path::Path, args: &str) -> std::process::ExitStatus {
    let script = format!("sleep 0.3; exec {} --root {} {args}", env!("CARGO_BIN_EXE_lignite"), root.display());
    let mut child = Command::new("sh").args(["-c", &script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    drop(child.stderr.take());
    child.wait().unwrap()
}

#[test]
fn commands_survive_a_closed_pipe() {
    let root = std::env::temp_dir().join(format!("lignite-pipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let lignite = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_lignite")).arg("--root").arg(&root).arg("--dry-run").args(args).output().unwrap();
    assert!(lignite(&["init", "--wan", "eth0", "--lan", "eth1"]).status.success());

    // Read-only commands that print several lines.
    for args in ["status", "render", "check"] {
        let status = run_with_closed_output(&root, args);
        assert!(status.success(), "`lignite {args}` with closed output ended with {status}");
    }

    // An apply must run to completion even though its progress lines have
    // nowhere to go; dying half-way would leave the router half-configured.
    let status = run_with_closed_output(&root, "--dry-run apply --yes");
    assert!(status.success(), "`lignite apply` with closed output ended with {status}");
    let state = std::fs::read_to_string(root.join("var/lib/lignite/state.json")).unwrap();
    assert!(state.contains("\"applied\": true"), "{state}");
    assert!(root.join("etc/nftables.conf").exists());
    let _ = std::fs::remove_dir_all(&root);
}
