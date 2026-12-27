//! An example Lignite plugin, and the starting point for writing one.
//!
//! A plugin is a folder under `/usr/local/lib/lignite/plugins/` holding a
//! manifest (`plugin.json`, see `plugin_hello.json` beside this file) and one
//! native program. Lignite starts the program once per request, writes the
//! request to its standard input as JSON, and reads the answer from its
//! standard output as JSON. Nothing else is shared: no library to link, no
//! language to use. This one is Rust with `serde_json` because that is what
//! is at hand here; `docs/PLUGINS.md` describes the JSON for any language
//! that compiles to a native executable.
//!
//! To try it on a router:
//!
//! ```text
//! cargo build --release --example plugin_hello
//! install -D target/release/examples/plugin_hello /usr/local/lib/lignite/plugins/hello/hello
//! install -m 644 crates/lignite/examples/plugin_hello.json /usr/local/lib/lignite/plugins/hello/plugin.json
//! lignite plugins
//! ```
//!
//! What it does when switched on: writes its greeting to a file, and asks the
//! firewall to open one TCP port to the networks named in its settings. It
//! never writes a firewall rule itself; it says what it needs and the router
//! writes the rules.

use serde_json::{json, Value};
use std::io::Read;

const FILE: &str = "/etc/lignite-hello/greeting";

fn main() {
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        std::process::exit(2);
    }
    let request: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            // Anything on standard error ends up in the router's journal.
            eprintln!("the request is not JSON: {e}");
            std::process::exit(2);
        }
    };
    let settings = &request["settings"];

    // Lignite's own tests use this to see what happens when a plugin's
    // program goes wrong. A real plugin has nothing like it.
    match settings["testFault"].as_str() {
        Some("crash") => {
            eprintln!("crashing on purpose");
            std::process::exit(3);
        }
        Some("hang") => std::thread::sleep(std::time::Duration::from_secs(3600)),
        Some("garbage") => {
            println!("this is not an answer");
            return;
        }
        Some("inject") => {
            // A rule description that tries to close the comment and add a rule of its own.
            println!("{}", json!({ "firewall": [{ "kind": "open", "zones": [], "port": 1, "protocol": "tcp", "label": "x\" accept comment \"y" }] }));
            return;
        }
        _ => {}
    }

    let answer = match request["call"].as_str() {
        Some("plan") => plan(&request),
        Some("status") => json!({ "status": { "greeting": settings["greeting"], "writtenTo": FILE, "switchedOn": request["enabled"] } }),
        Some("action") if request["action"] == "wave" => json!({}),
        Some("action") => json!({ "error": format!("Hello has no action named {}.", request["action"]) }),
        _ => json!({ "error": "Hello does not know that call." }),
    };
    println!("{answer}");
}

/// What this configuration needs from the plugin. It must not touch the
/// system, and must answer the same for the same request: Lignite asks
/// whenever it checks, previews or applies a configuration.
fn plan(request: &Value) -> Value {
    // Switched off: everything but services to stop would be ignored, and this plugin runs none.
    if request["enabled"] != true {
        return json!({});
    }
    let settings = &request["settings"];
    let greeting = settings["greeting"].as_str().unwrap_or_default();
    let port = settings["port"].as_u64().unwrap_or(0);
    let networks: Vec<&str> = settings["networks"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();

    // Paths in issues point into the configuration, so the console can show where the trouble is.
    let mut issues = vec![];
    if greeting.trim().is_empty() {
        issues.push(json!({ "severity": "warning", "path": "plugins.hello.settings.greeting", "message": "There is no greeting to write." }));
    }
    if port == 0 || port > 65535 {
        issues.push(json!({ "severity": "error", "path": "plugins.hello.settings.port", "message": "The port must be between 1 and 65535." }));
    }
    // The whole configuration is in the request, for checks like this one.
    let known: Vec<&str> = request["config"]["networks"].as_array().map(|a| a.iter().filter_map(|n| n["name"].as_str()).collect()).unwrap_or_default();
    for (i, name) in networks.iter().enumerate().filter(|(_, n)| !known.contains(n)) {
        issues.push(json!({ "severity": "error", "path": format!("plugins.hello.settings.networks[{i}]"), "message": format!("Unknown network {name}.") }));
    }
    if issues.iter().any(|i| i["severity"] == "error") {
        return json!({ "issues": issues });
    }

    let mut firewall = vec![];
    if !networks.is_empty() {
        firewall.push(json!({ "kind": "open", "zones": networks, "port": port, "protocol": "tcp", "label": "hello" }));
    }
    json!({
        "issues": issues,
        "firewall": firewall,
        "files": [{ "path": FILE, "content": format!("{greeting}\n"), "mode": 0o644 }],
    })
}
