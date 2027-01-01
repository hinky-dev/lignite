//! Finding plugins and asking them.
//!
//! A plugin is a separate program, whichever kind it is. One written by
//! someone else is a folder under [`PLUGIN_DIR`] holding a manifest and a
//! native executable. One that ships with Lignite lives inside this binary
//! and is reached the same way: Lignite starts itself with `plugin-run` and
//! exchanges the same JSON, so what ships is held to the contract anyone
//! else has to meet.
//!
//! [`resolve`] is the one place that asks every plugin what a configuration
//! needs from it. A plugin that is switched on and cannot be asked leaves the
//! result marked incomplete, and nothing is generated from it.

pub mod elf;
pub mod os;
pub mod people;
pub mod tor;
pub mod tor_control;

use crate::sys::Sys;
use lignite_core::plugin::{valid_id, Answer, Call, Contributions, Facts, Manifest, Request, MANIFEST_FILE, PLUGIN_DIR, PROTOCOL};
use lignite_core::{Config, Resolved};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Part of this Lignite.
    Shipped,
    /// A folder someone put on this router.
    Local,
}

/// A plugin this router knows about, usable or not.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub manifest: Manifest,
    pub origin: Origin,
    /// A local plugin's program.
    program: Option<PathBuf>,
    /// Why it cannot be used, as the end of a sentence about it.
    pub problem: Option<String>,
    /// Something worth knowing that does not stop it being used.
    pub note: Option<String>,
}

/// The longest a plugin may take to answer, and the most it may say.
const PLAN_TIME: Duration = Duration::from_secs(10);
const ACTION_TIME: Duration = Duration::from_secs(30);
const MAX_ANSWER: u64 = 4 * 1024 * 1024;
/// Set in the environment of every plugin program Lignite starts, to the
/// plugin's id. A process that has it never starts a plugin itself: a plugin
/// that ran `lignite`, which asked the plugins, would otherwise start itself
/// again without end.
const INSIDE: &str = "LIGNITE_PLUGIN";

fn refuse_nested(inside: Option<std::ffi::OsString>) -> Result<(), String> {
    match inside {
        Some(id) => Err(format!("plugins cannot be asked from inside a plugin ({})", id.to_string_lossy())),
        None => Ok(()),
    }
}

/// The plugins that ship inside this binary.
fn shipped() -> Vec<Manifest> {
    vec![tor::manifest(), os::manifest(), people::manifest()]
}

/// A shipped plugin's answer. This is what `lignite plugin-run` prints.
pub fn answer_shipped(id: &str, request: &Request) -> Option<Answer> {
    match id {
        tor::ID => Some(tor::answer(request)),
        os::ID => Some(os::answer(request)),
        people::ID => Some(people::answer(request)),
        _ => None,
    }
}

/// `lignite plugin-run ID`: one request on standard input, one answer on
/// standard output.
pub fn run_shipped(id: &str) -> anyhow::Result<()> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let request: Request = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("the request is not valid: {e}"))?;
    let answer = answer_shipped(id, &request).ok_or_else(|| anyhow::anyhow!("no plugin named {id} ships with this Lignite"))?;
    println!("{}", serde_json::to_string(&answer)?);
    Ok(())
}

fn broken(id: &str, origin: Origin, problem: String) -> Plugin {
    let manifest = Manifest { id: id.to_string(), name: id.to_string(), ..Manifest::default() };
    Plugin { manifest, origin, program: None, problem: Some(problem), note: None }
}

/// Reads one plugin folder.
fn local(dir: &Path, folder: &str, taken: &[String]) -> Plugin {
    let text = match std::fs::read_to_string(dir.join(MANIFEST_FILE)) {
        Ok(t) => t,
        Err(e) => return broken(folder, Origin::Local, format!("its {MANIFEST_FILE} cannot be read ({e})")),
    };
    let manifest: Manifest = match serde_json::from_str(&text) {
        Ok(m) => m,
        Err(e) => return broken(folder, Origin::Local, format!("its {MANIFEST_FILE} is not valid ({e})")),
    };
    let mut plugin = Plugin { manifest, origin: Origin::Local, program: None, problem: None, note: None };
    let m = &plugin.manifest;
    plugin.problem = if m.id != folder {
        // The folder is what the administrator sees and removes, so it is the name that counts.
        let said = m.id.clone();
        plugin.manifest.id = folder.to_string();
        Some(format!("its manifest calls it {said:?}, which is not the name of its folder"))
    } else if let Some(p) = m.problem() {
        Some(p)
    } else if taken.contains(&m.id) {
        Some("a plugin of that name ships with Lignite".into())
    } else {
        match m.program.as_deref() {
            None | Some("") => Some("its manifest names no program".into()),
            Some(name) if name.contains('/') || name.starts_with('.') => Some("its program must be a file in its own folder".into()),
            Some(name) => {
                let path = dir.join(name);
                match check_program(&path) {
                    Ok(elf) => {
                        plugin.program = Some(path);
                        if elf.dynamic {
                            plugin.note = Some("Its program uses shared libraries from this system, so it may stop working after an upgrade or on another distribution. A statically linked program does not have that weakness.".into());
                        }
                        None
                    }
                    Err(why) => Some(format!("its program {why}")),
                }
            }
        }
    };
    plugin
}

fn check_program(path: &Path) -> Result<elf::Elf, String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).map_err(|_| "is missing".to_string())?;
    if !meta.is_file() {
        return Err("is not a regular file".into());
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err("is not marked executable".into());
    }
    let mut head = vec![];
    std::fs::File::open(path).and_then(|f| f.take(elf::HEAD as u64).read_to_end(&mut head)).map_err(|e| format!("cannot be read ({e})"))?;
    elf::inspect(&head)
}

/// Every plugin this router knows about: those that ship with Lignite, then
/// the folders under [`PLUGIN_DIR`], by name.
pub fn discover(sys: &Sys) -> Vec<Plugin> {
    let mut found: Vec<Plugin> = shipped().into_iter().map(|manifest| Plugin { manifest, origin: Origin::Shipped, program: None, problem: None, note: None }).collect();
    let taken: Vec<String> = found.iter().map(|p| p.manifest.id.clone()).collect();
    for folder in sys.list(PLUGIN_DIR) {
        let dir = sys.path(PLUGIN_DIR).join(&folder);
        if !dir.is_dir() {
            continue;
        }
        found.push(if valid_id(&folder) { local(&dir, &folder, &taken) } else { broken(&folder, Origin::Local, "its folder's name must be a lowercase letter followed by lowercase letters, digits or dashes".into()) });
    }
    found
}

fn facts(sys: &Sys, demo: bool) -> Facts {
    let root = (sys.root != Path::new("/")).then(|| sys.root.display().to_string());
    if demo {
        return Facts { root, demo, ..Facts::debian() };
    }
    Facts { root, demo, ..Facts::on(&platform(sys)) }
}

/// Answers to `plan` already given. A plan depends on nothing but the
/// request, so the same request need not start the program again; status
/// pages and the firewall's reloads ask for the same one many times.
static PLANS: Mutex<Vec<(String, Answer)>> = Mutex::new(Vec::new());
const PLANS_KEPT: usize = 32;

fn cache_key(plugin: &Plugin, request: &str) -> String {
    // A local plugin's program can be replaced under the same name.
    let stamp = plugin.program.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| format!("{:?}:{}", m.modified().ok(), m.len())).unwrap_or_default();
    format!("{}\n{stamp}\n{request}", plugin.manifest.id)
}

/// Puts one request to a plugin. `Err` is the end of a sentence about the
/// plugin saying why there is no answer.
fn ask(plugin: &Plugin, request: &Request) -> Result<Answer, String> {
    if let Some(problem) = &plugin.problem {
        return Err(problem.clone());
    }
    let text = serde_json::to_string(request).map_err(|e| format!("the request could not be written ({e})"))?;
    let key = (request.call == Call::Plan).then(|| cache_key(plugin, &text));
    if let Some(key) = &key {
        if let Some((_, answer)) = PLANS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| k == key) {
            return Ok(answer.clone());
        }
    }
    let limit = if request.call == Call::Plan { PLAN_TIME } else { ACTION_TIME };
    let answer = match (&plugin.program, plugin.origin) {
        (Some(program), _) => converse(Command::new(program).current_dir(program.parent().unwrap_or(Path::new("/"))), &plugin.manifest.id, &text, limit)?,
        (None, Origin::Shipped) => ask_shipped(&plugin.manifest.id, request, &text, limit)?,
        (None, Origin::Local) => return Err("its program is missing".into()),
    };
    if let Some(key) = key {
        let mut plans = PLANS.lock().unwrap_or_else(|e| e.into_inner());
        if plans.len() >= PLANS_KEPT {
            plans.remove(0);
        }
        plans.push((key, answer.clone()));
    }
    Ok(answer)
}

/// A shipped plugin is this same program, started again in plugin mode.
#[cfg(not(test))]
fn ask_shipped(id: &str, _request: &Request, text: &str, limit: Duration) -> Result<Answer, String> {
    // The running program, even if an update has since replaced the file it was started from.
    let own = Path::new("/proc/self/exe");
    let exe = if own.exists() { own.to_path_buf() } else { std::env::current_exe().map_err(|e| format!("Lignite cannot find its own program ({e})"))? };
    converse(Command::new(exe).args(["plugin-run", id]), id, text, limit)
}

/// The unit tests of this crate run inside the test program, which has no
/// plugin mode to start; they call the plugin directly. The tests under
/// `tests/` run the real binary and go through the real thing.
#[cfg(test)]
fn ask_shipped(id: &str, request: &Request, _text: &str, _limit: Duration) -> Result<Answer, String> {
    answer_shipped(id, request).ok_or_else(|| "it does not ship with this Lignite".to_string())
}

/// Starts a plugin's program, hands it the request and reads its answer.
fn converse(command: &mut Command, id: &str, request: &str, limit: Duration) -> Result<Answer, String> {
    refuse_nested(std::env::var_os(INSIDE))?;
    let mut child = command
        .env_clear()
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LANG", "C.UTF-8")
        .env(INSIDE, id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("its program could not be started ({e})"))?;
    // Each pipe gets its own thread, so a program that fills one before
    // reading another cannot stall the exchange.
    let mut stdin = child.stdin.take().expect("piped");
    let input = request.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let read = |pipe: Box<dyn Read + Send>, most: u64| {
        std::thread::spawn(move || {
            let mut out = vec![];
            let _ = pipe.take(most).read_to_end(&mut out);
            out
        })
    };
    let stdout = read(Box::new(child.stdout.take().expect("piped")), MAX_ANSWER + 1);
    let stderr = read(Box::new(child.stderr.take().expect("piped")), 64 * 1024);

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("its program did not answer within {} seconds", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(e) => return Err(format!("its program could not be waited for ({e})")),
        }
    };
    let _ = writer.join();
    let out = stdout.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).trim().to_string();
    if !said.is_empty() {
        // Whatever a plugin says on the side belongs in the journal.
        for line in said.lines().take(20) {
            eprintln!("lignite: plugin {id}: {line}");
        }
    }
    if !status.success() {
        let why = said.lines().last().unwrap_or("it said nothing").to_string();
        return Err(format!("its program failed ({status}): {why}"));
    }
    if out.len() as u64 > MAX_ANSWER {
        return Err("its program's answer is too large".into());
    }
    serde_json::from_slice(&out).map_err(|e| format!("its program's answer is not a valid one ({e})"))
}

fn request(sys: &Sys, cfg: &Config, plugin: &Plugin, call: Call, demo: bool) -> Request {
    let state = cfg.plugins.get(&plugin.manifest.id);
    // A plugin switched on without settings of its own starts from the ones its manifest gives.
    let settings = state.map(|s| s.settings.clone()).filter(|v| !v.is_null()).unwrap_or_else(|| plugin.manifest.settings.clone());
    Request { protocol: PROTOCOL, call, enabled: state.is_some_and(|s| s.enabled), config: cfg.clone(), settings, facts: facts(sys, demo), action: String::new(), args: Value::Null }
}

/// Asks every plugin what this configuration needs from it.
pub fn resolve<'a>(sys: &Sys, cfg: &'a Config) -> Resolved<'a> {
    let mut ext = Contributions::default();
    let found = discover(sys);
    for plugin in &found {
        let id = &plugin.manifest.id;
        let request = request(sys, cfg, plugin, Call::Plan, false);
        match ask(plugin, &request) {
            Ok(answer) => ext.add(cfg, id, request.enabled, answer),
            Err(why) if request.enabled => ext.fail(id, why),
            // Switched off and unusable: nothing to ask it for.
            Err(_) => {}
        }
    }
    for (id, state) in &cfg.plugins {
        if state.enabled && valid_id(id) && !found.iter().any(|p| &p.manifest.id == id) {
            ext.fail(id, "it is not installed on this router");
        }
    }
    // What the system itself has to say about this configuration.
    ext.issues.extend(crate::wifi::issues(sys, cfg));
    Resolved { cfg, ext, platform: platform(sys) }
}

/// The system this router runs on, for everything that is named differently from one to the next.
pub fn platform(sys: &Sys) -> lignite_core::Platform {
    let machine = os::detect(sys);
    let packager = machine.os.packager.map(|p| if p == os::Packager::Pacman { "pacman" } else { "apt" });
    lignite_core::Platform::found(machine.os.kind.as_str(), &machine.arch.short(), packager)
}

/// [`resolve`], or an error when a switched-on plugin's part is missing.
/// Everything that generates files or rules goes through this.
pub fn complete<'a>(sys: &Sys, cfg: &'a Config) -> anyhow::Result<Resolved<'a>> {
    let resolved = resolve(sys, cfg);
    resolved.ext.ensure_complete().map_err(|e| anyhow::anyhow!(e))?;
    Ok(resolved)
}

fn find(sys: &Sys, id: &str) -> Result<Plugin, String> {
    discover(sys).into_iter().find(|p| p.manifest.id == id).ok_or_else(|| format!("No plugin named {id} is installed on this router."))
}

/// What a plugin observes right now, for its page.
pub fn status(sys: &Sys, cfg: &Config, id: &str, demo: bool) -> Result<Value, String> {
    let plugin = find(sys, id)?;
    let answer = ask(&plugin, &request(sys, cfg, &plugin, Call::Status, demo)).map_err(|why| format!("The {id} plugin could not be asked: {why}."))?;
    match answer.error {
        Some(e) => Err(e),
        None => Ok(answer.status),
    }
}

/// Presses one of a plugin's buttons.
pub fn action(sys: &Sys, cfg: &Config, id: &str, name: &str, args: Value, demo: bool) -> Result<(), String> {
    let plugin = find(sys, id)?;
    if !plugin.manifest.actions.iter().any(|a| a.id == name) {
        return Err(format!("The {id} plugin has no action named {name}."));
    }
    let mut request = request(sys, cfg, &plugin, Call::Action, demo);
    if !request.enabled {
        return Err(format!("The {id} plugin is switched off."));
    }
    request.action = name.to_string();
    request.args = args;
    let answer = ask(&plugin, &request).map_err(|why| format!("The {id} plugin could not be asked: {why}."))?;
    answer.error.map_or(Ok(()), Err)
}

/// Every plugin, for the console's Plugins page and its navigation.
/// `enabled` is what the given configuration says.
pub fn list(sys: &Sys, cfg: &Config) -> Value {
    let plugins: Vec<Value> = discover(sys)
        .into_iter()
        .map(|p| {
            let enabled = cfg.plugins.get(&p.manifest.id).is_some_and(|s| s.enabled);
            let mut v = serde_json::to_value(&p.manifest).unwrap_or_default();
            v["origin"] = json!(if p.origin == Origin::Shipped { "shipped" } else { "local" });
            v["enabled"] = json!(enabled);
            v["problem"] = json!(p.problem);
            v["note"] = json!(p.note);
            v
        })
        .collect();
    json!({ "plugins": plugins, "folder": PLUGIN_DIR })
}

/// What the plugins change about a configuration, in a form the console can
/// show: the effects the core honours, and each firewall request in words.
pub fn summary(resolved: &Resolved) -> Value {
    let firewall: Vec<Value> = resolved.ext.firewall.iter().map(|(id, f)| json!({ "plugin": id, "text": f.describe() })).collect();
    json!({
        "effects": resolved.ext.effects,
        "ipv6OffBy": resolved.ext.ipv6_off_by,
        "noIpv6By": resolved.ext.no_ipv6_by,
        "firewall": firewall,
        "failed": resolved.ext.failed.iter().map(|(id, why)| json!({ "plugin": id, "why": why })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lignite_core::config::PluginState;

    fn scratch(name: &str) -> (Sys, PathBuf) {
        let root = std::env::temp_dir().join(format!("lignite-plugins-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sys = Sys::new(Some(root.clone()), false);
        (sys, root)
    }

    fn folder(sys: &Sys, id: &str, manifest: &str, program: Option<(&str, &[u8], u32)>) {
        use std::os::unix::fs::PermissionsExt;
        let dir = sys.path(PLUGIN_DIR).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        if let Some((name, bytes, mode)) = program {
            std::fs::write(dir.join(name), bytes).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    fn manifest(id: &str) -> String {
        json!({ "id": id, "name": "Hello", "summary": "Says hello.", "version": "1.0", "protocol": PROTOCOL, "program": "hello", "nav": { "label": "Hello" } }).to_string()
    }

    #[test]
    fn folders_are_checked_before_anything_runs() {
        let (sys, root) = scratch("folders");
        // A small native program that does nothing stands in for a plugin's.
        // Never this test program: run as a plugin it would run these tests
        // again, which would run it again.
        let me = std::fs::read("/bin/true").or_else(|_| std::fs::read("/usr/bin/true")).unwrap();
        folder(&sys, "good", &manifest("good"), Some(("hello", &me, 0o755)));
        folder(&sys, "script", &manifest("script"), Some(("hello", b"#!/bin/sh\necho '{}'\n", 0o755)));
        folder(&sys, "noexec", &manifest("noexec"), Some(("hello", &me, 0o644)));
        folder(&sys, "missing", &manifest("missing"), None);
        folder(&sys, "renamed", &manifest("other"), Some(("hello", &me, 0o755)));
        folder(&sys, "garbled", "{ not json", None);
        folder(&sys, "tor", &manifest("tor"), Some(("hello", &me, 0o755)));
        folder(&sys, "old", &manifest("old").replace(&format!("\"protocol\":{PROTOCOL}"), "\"protocol\":99"), Some(("hello", &me, 0o755)));
        folder(&sys, "outside", &manifest("outside").replace("\"program\":\"hello\"", "\"program\":\"../good/hello\""), None);
        std::fs::create_dir_all(sys.path(PLUGIN_DIR).join("Bad Name")).unwrap();

        let found = discover(&sys);
        let get = |id: &str| found.iter().find(|p| p.manifest.id == id && p.origin == Origin::Local).unwrap_or_else(|| panic!("{id} not listed"));
        assert_eq!(found[0].manifest.id, "tor", "what ships comes first");
        assert_eq!(found[0].origin, Origin::Shipped);
        assert_eq!(get("good").problem, None);
        assert!(get("script").problem.as_deref().unwrap().contains("is a script"));
        assert!(get("noexec").problem.as_deref().unwrap().contains("not marked executable"));
        assert!(get("missing").problem.as_deref().unwrap().contains("is missing"));
        assert!(get("renamed").problem.as_deref().unwrap().contains("not the name of its folder"));
        assert!(get("garbled").problem.as_deref().unwrap().contains("is not valid"));
        assert!(get("tor").problem.as_deref().unwrap().contains("ships with Lignite"));
        assert!(get("old").problem.as_deref().unwrap().contains("version 99"));
        assert!(get("outside").problem.as_deref().unwrap().contains("in its own folder"));
        assert!(get("Bad Name").problem.as_deref().unwrap().contains("folder's name"));

        // Switched on and unusable, or switched on and not there: nothing may be generated.
        let mut cfg = Config::demo();
        assert_eq!(resolve(&sys, &cfg).ext.ensure_complete(), Ok(()), "unusable plugins that are off are no one's problem");
        cfg.plugins.insert("script".into(), PluginState { enabled: true, settings: Value::Null });
        let r = resolve(&sys, &cfg);
        assert!(r.ext.ensure_complete().unwrap_err().contains("script"));
        assert!(lignite_core::has_errors(&lignite_core::validate(&r)));
        assert!(complete(&sys, &cfg).is_err());
        cfg.plugins.clear();
        cfg.plugins.insert("gone".into(), PluginState { enabled: true, settings: Value::Null });
        assert!(resolve(&sys, &cfg).ext.ensure_complete().unwrap_err().contains("not installed"));
        cfg.plugins.get_mut("gone").unwrap().enabled = false;
        assert_eq!(resolve(&sys, &cfg).ext.ensure_complete(), Ok(()));

        // The list the console gets.
        let listed = list(&sys, &cfg);
        let tor = &listed["plugins"][0];
        assert_eq!((tor["id"].as_str(), tor["origin"].as_str(), tor["enabled"].as_bool(), tor["nav"]["label"].as_str()), (Some("tor"), Some("shipped"), Some(false), Some("Tor")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_program_that_misbehaves_is_an_error_not_a_gap() {
        // Standard tools stand in for plugin programs here; `discover` would
        // refuse none of them for being what they are, only `converse` is under test.
        let run = |program: &str, args: &[&str], limit: Duration| converse(Command::new(program).args(args), "x", "{}", limit);
        assert!(run("/bin/false", &[], PLAN_TIME).unwrap_err().contains("failed"));
        assert!(run("/bin/sleep", &["5"], Duration::from_millis(200)).unwrap_err().contains("did not answer"));
        assert!(run("/bin/echo", &["not json"], PLAN_TIME).unwrap_err().contains("not a valid one"));
        assert!(run("/nonexistent/program", &[], PLAN_TIME).unwrap_err().contains("could not be started"));
        assert_eq!(run("/bin/echo", &["{}"], PLAN_TIME), Ok(Answer::default()));
        // A program Lignite starts is told it is a plugin, and a process that
        // has been told so starts none: no plugin can set off a chain of them.
        let told = run("/bin/sh", &["-c", "printf '{\"error\":\"%s\"}' \"$LIGNITE_PLUGIN\""], PLAN_TIME).unwrap();
        assert_eq!(told.error.as_deref(), Some("x"));
        assert!(refuse_nested(Some("tor".into())).unwrap_err().contains("inside a plugin (tor)"));
        assert_eq!(refuse_nested(None), Ok(()));
        // What it read is what was sent.
        let echoed = converse(&mut Command::new("/bin/cat"), "x", r#"{"issues":[{"severity":"warning","path":"p","message":"m"}]}"#, PLAN_TIME).unwrap();
        assert_eq!(echoed.issues[0].message, "m");
    }
}
