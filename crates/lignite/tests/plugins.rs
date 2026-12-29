//! Plugins end to end, through the real binary: one that ships inside
//! Lignite (Tor) and one in a folder (the example plugin), both reached as
//! separate programs; and what happens when a plugin cannot be used.

use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PLUGINS: &str = "usr/local/lib/lignite/plugins";

struct Router {
    root: PathBuf,
}

impl Router {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("lignite-plugins-it-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let router = Self { root };
        let made = router.run(&["init", "--wan", "eth0", "--lan", "eth1"]);
        assert!(made.status.success(), "{}", text(&made));
        router
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lignite"));
        c.arg("--root").arg(&self.root).arg("--dry-run").args(args);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn config_path(&self) -> PathBuf {
        self.root.join("etc/lignite/config.json")
    }

    fn config(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.config_path()).unwrap()).unwrap()
    }

    fn set_config(&self, config: &Value) {
        std::fs::write(self.config_path(), serde_json::to_string_pretty(config).unwrap()).unwrap();
    }

    /// Puts a plugin folder on the router.
    fn install(&self, id: &str, manifest: &str, program: Option<(&[u8], u32)>) {
        let dir = self.root.join(PLUGINS).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), manifest).unwrap();
        if let Some((bytes, mode)) = program {
            std::fs::write(dir.join("hello"), bytes).unwrap();
            std::fs::set_permissions(dir.join("hello"), std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    fn install_hello(&self) {
        self.install("hello", include_str!("../examples/plugin_hello.json"), Some((&std::fs::read(example()).unwrap(), 0o755)));
    }

    fn listed(&self) -> Vec<Value> {
        let out = self.run(&["plugins", "list", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["plugins"].as_array().unwrap().clone()
    }

    fn rendered(&self, path: &str) -> Option<String> {
        let out_dir = self.root.join("rendered");
        let _ = std::fs::remove_dir_all(&out_dir);
        let out = self.run(&["render", "--out", out_dir.to_str().unwrap()]);
        assert!(out.status.success(), "{}", text(&out));
        std::fs::read_to_string(out_dir.join(path.trim_start_matches('/'))).ok()
    }
}

impl Drop for Router {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// The example plugin. `cargo test` builds examples beside the tests; when
/// only this test was asked for, it is built here.
fn example() -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_BIN_EXE_lignite")).parent().unwrap();
    let path = dir.join("examples/plugin_hello");
    BUILT.call_once(|| {
        if path.exists() {
            return;
        }
        let mut build = Command::new(env!("CARGO"));
        build.args(["build", "--locked", "--package", "lignite", "--example", "plugin_hello"]);
        if dir.ends_with("release") {
            build.arg("--release");
        }
        let out = build.output().expect("cargo can be run");
        assert!(out.status.success(), "building the example plugin: {}", text(&out));
    });
    assert!(path.exists(), "the example plugin was not built at {}", path.display());
    path
}

#[test]
fn a_plugin_that_ships_with_lignite_is_reached_as_a_separate_program() {
    let router = Router::new("tor");
    let tor = router.listed().into_iter().find(|p| p["id"] == "tor").unwrap();
    assert_eq!((tor["origin"].as_str(), tor["enabled"].as_bool(), tor["problem"].is_null()), (Some("shipped"), Some(false), true));
    assert!(router.rendered("/etc/tor/torrc").is_none(), "nothing of Tor's while it is off");

    // Switching it on with the command, then giving it something to do.
    let out = router.run(&["plugins", "enable", "tor"]);
    assert!(out.status.success() && text(&out).contains("switched on"), "{}", text(&out));
    let mut config = router.config();
    assert_eq!(config["plugins"]["tor"]["enabled"], true);
    config["plugins"]["tor"]["settings"] = json!({ "scope": "networks", "networks": ["LAN"] });
    router.set_config(&config);
    let torrc = router.rendered("/etc/tor/torrc").expect("Tor's own file");
    assert!(torrc.contains("TransPort 192.168.10.1:9040"), "{torrc}");
    let rules = router.rendered("/etc/nftables.conf").unwrap();
    assert!(rules.contains("redirect to :9040 comment \"tor: all tcp\"") && rules.contains("tor: only tcp and dns leave"), "{rules}");
    let check = text(&router.run(&["check"]));
    assert!(check.contains("plugins.tor.settings.scope") && check.contains("Configuration is valid"), "{check}");

    // Its own errors stop the configuration.
    config["plugins"]["tor"]["settings"] = json!({ "scope": "networks", "networks": ["Nowhere"] });
    router.set_config(&config);
    let out = router.run(&["check"]);
    assert!(!out.status.success() && text(&out).contains("Unknown network Nowhere"), "{}", text(&out));

    // A file written by 0.1.18 keeps Tor on, with the settings it had.
    let mut old = router.config();
    old["version"] = json!(1);
    old.as_object_mut().unwrap().remove("plugins");
    old["tor"] = json!({ "scope": "all", "networks": [], "routerTraffic": "tor", "directNtp": true });
    router.set_config(&old);
    let rules = router.rendered("/etc/nftables.conf").unwrap();
    assert!(rules.contains("chain output_nat") && rules.contains("meta skuid \"debian-tor\" accept"), "{rules}");
    assert!(router.rendered("/etc/resolv.conf").unwrap().contains("nameserver 127.0.0.2"));
    assert!(router.listed().iter().any(|p| p["id"] == "tor" && p["enabled"] == true));

    // Switched off: no trace again.
    let out = router.run(&["plugins", "disable", "tor"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!router.rendered("/etc/nftables.conf").unwrap().contains("tor"));
    assert_eq!(router.config()["version"], 2, "what is written back is the current shape");

    // A plugin's program never starts plugins itself, so none can set off a chain of them.
    router.run(&["plugins", "enable", "tor"]);
    let out = router.command(&["check"]).env("LIGNITE_PLUGIN", "something").output().unwrap();
    assert!(!out.status.success() && text(&out).contains("inside a plugin"), "{}", text(&out));
}

#[test]
fn a_plugin_in_a_folder_is_found_run_and_held_to_the_contract() {
    let router = Router::new("hello");
    router.install_hello();
    let hello = router.listed().into_iter().find(|p| p["id"] == "hello").expect("the folder is listed");
    assert_eq!((hello["origin"].as_str(), hello["problem"].is_null(), hello["nav"]["parent"].as_str(), hello["zoneLists"][0].as_str()), (Some("local"), true, Some("system"), Some("networks")));
    assert!(router.rendered("/etc/lignite-hello/greeting").is_none(), "nothing of its own while it is off");

    let out = router.run(&["plugins", "enable", "hello"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(router.rendered("/etc/lignite-hello/greeting").as_deref(), Some("Hello from a plugin\n"), "it starts from its manifest's settings");

    // Its settings, and what it asks of the firewall: the router writes the rule.
    let mut config = router.config();
    config["plugins"]["hello"]["settings"] = json!({ "greeting": "Good morning", "port": 8089, "networks": ["LAN"] });
    router.set_config(&config);
    assert_eq!(router.rendered("/etc/lignite-hello/greeting").as_deref(), Some("Good morning\n"));
    let rules = router.rendered("/etc/nftables.conf").unwrap();
    assert!(rules.contains("iifname \"eth1\" tcp dport 8089 accept comment \"LAN hello\""), "{rules}");
    // Its own checks are part of checking the configuration.
    config["plugins"]["hello"]["settings"]["networks"] = json!(["Nowhere"]);
    router.set_config(&config);
    let out = router.run(&["check"]);
    assert!(!out.status.success() && text(&out).contains("plugins.hello.settings.networks[0]"), "{}", text(&out));

    // A program that goes wrong stops everything, and says which plugin it was.
    for (fault, said) in [("crash", "failed"), ("garbage", "not a valid one"), ("inject", "quote")] {
        config["plugins"]["hello"]["settings"] = json!({ "testFault": fault });
        router.set_config(&config);
        for command in [&["check"][..], &["render"][..], &["apply", "--confirm", "0"][..]] {
            let out = router.run(command);
            assert!(!out.status.success(), "{fault}: {command:?} went ahead: {}", text(&out));
            assert!(text(&out).contains("hello plugin could not be used") && text(&out).contains(said), "{fault} {command:?}: {}", text(&out));
        }
    }
    assert!(!router.root.join("etc/nftables.conf").exists(), "nothing was written by the refused applies");

    // Switched off, its faults are nobody's problem.
    let out = router.run(&["plugins", "disable", "hello"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(router.run(&["check"]).status.success());
}

#[test]
fn what_is_not_a_native_program_is_never_run() {
    let router = Router::new("refused");
    let manifest = |id: &str| include_str!("../examples/plugin_hello.json").replace("\"id\": \"hello\"", &format!("\"id\": \"{id}\""));
    let marker = router.root.join("ran");
    let script = format!("#!/bin/sh\ntouch {}\necho '{{}}'\n", marker.display());
    router.install("script", &manifest("script"), Some((script.as_bytes(), 0o755)));
    router.install("empty", &manifest("empty"), None);
    router.install("notrun", &manifest("notrun"), Some((&std::fs::read(example()).unwrap(), 0o644)));
    let listed = router.listed();
    let problem = |id: &str| listed.iter().find(|p| p["id"] == id).unwrap()["problem"].as_str().unwrap_or_default().to_string();
    assert!(problem("script").contains("is a script"), "{}", problem("script"));
    assert!(problem("empty").contains("is missing"));
    assert!(problem("notrun").contains("not marked executable"));

    // It cannot be switched on from the command line...
    let out = router.run(&["plugins", "enable", "script"]);
    assert!(!out.status.success() && text(&out).contains("is a script"), "{}", text(&out));
    // ...and a configuration that has it on anyway is refused, not half-applied.
    let mut config = router.config();
    config["plugins"] = json!({ "script": { "enabled": true, "settings": {} }, "ghost": { "enabled": true, "settings": {} } });
    router.set_config(&config);
    let out = router.run(&["check"]);
    assert!(!out.status.success() && text(&out).contains("is a script") && text(&out).contains("ghost plugin could not be used: it is not installed"), "{}", text(&out));
    assert!(!router.run(&["apply", "--confirm", "0"]).status.success());
    assert!(!marker.exists(), "the script was never run");
    assert!(!router.run(&["plugins", "enable", "nothing-here"]).status.success());
}

#[test]
fn the_operating_system_plugin_sees_the_machine_and_asks_nothing_of_the_configuration() {
    let router = Router::new("os");
    let os = router.listed().into_iter().find(|p| p["id"] == "os").unwrap();
    assert_eq!((os["origin"].as_str(), os["enabled"].as_bool(), os["problem"].is_null()), (Some("shipped"), Some(false), true));
    assert_eq!((os["nav"]["label"].as_str(), os["nav"]["after"].as_str(), os["nav"]["parent"].is_null()), (Some("Operating system"), Some("system"), true));
    assert_eq!(os["actions"].as_array().map(Vec::len), Some(2));

    // The machine, as files say it is: a Raspberry Pi running the 64-bit Raspberry Pi OS.
    let put = |path: &str, text: &str| {
        let full = router.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    };
    put("etc/os-release", "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\nVERSION_ID=\"12\"\nVERSION_CODENAME=bookworm\n");
    put("etc/apt/sources.list.d/raspi.list", "deb http://archive.raspberrypi.com/debian/ bookworm main\n");
    put("proc/sys/kernel/arch", "aarch64\n");
    put("proc/sys/kernel/osrelease", "6.6.31+rpt-rpi-v8\n");
    put("proc/device-tree/model", "Raspberry Pi 4 Model B Rev 1.4\0");
    let shown = text(&router.run(&["os"]));
    for expected in ["Raspberry Pi OS (Debian GNU/Linux 12 (bookworm))", "ARM 64-bit (aarch64)", "6.6.31+rpt-rpi-v8", "Raspberry Pi 4 Model B Rev 1.4", "Packages:      apt", "not looked for yet"] {
        assert!(shown.contains(expected), "missing {expected:?} in:\n{shown}");
    }

    // Switched on, it changes nothing that is generated: it only looks.
    let before = (router.rendered("/etc/nftables.conf"), router.rendered("/etc/dnsmasq.d/lignite.conf"));
    let out = router.run(&["plugins", "enable", "os"]);
    assert!(out.status.success() && text(&out).contains("switched on"), "{}", text(&out));
    assert_eq!(before, (router.rendered("/etc/nftables.conf"), router.rendered("/etc/dnsmasq.d/lignite.conf")));
    assert!(text(&router.run(&["check"])).contains("Configuration is valid"));

    // Asked as the daemon asks it, as a separate program: what it reports, and that it starts no job on a stand-in.
    let ask = |call: &str, action: &str| {
        let request = json!({ "protocol": 1, "call": call, "enabled": true, "config": router.config(), "settings": {}, "facts": { "root": router.root, "demo": false }, "action": action });
        let mut child = Command::new(env!("CARGO_BIN_EXE_lignite")).args(["plugin-run", "os"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), request.to_string().as_bytes()).unwrap();
        serde_json::from_slice::<Value>(&child.wait_with_output().unwrap().stdout).unwrap()
    };
    let status = ask("status", "");
    let s = &status["status"];
    assert_eq!((s["os"]["kind"].as_str(), s["arch"]["family"].as_str(), s["arch"]["bits"].as_u64(), s["os"]["packager"].as_str()), (Some("raspberry-pi-os"), Some("arm"), Some(64), Some("apt")), "{status}");
    assert!(s["job"].is_null() && s["packages"]["checked"].is_null());
    assert!(ask("action", "upgrade")["error"].as_str().unwrap().contains("real router"));
    assert!(ask("action", "format-disk")["error"].as_str().unwrap().contains("no action named"));

    // The job itself, with commands off: it records that it looked.
    let out = router.run(&["os-job", "check"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!router.run(&["os-job", "reinstall"]).status.success());
    let state: Value = serde_json::from_str(&std::fs::read_to_string(router.root.join("var/lib/lignite/os/state.json")).unwrap()).unwrap();
    assert_eq!((state["last"]["kind"].as_str(), state["last"]["ok"].as_bool()), (Some("check"), Some(true)));
    assert!(text(&router.run(&["os"])).contains("Everything is up to date"));
}
