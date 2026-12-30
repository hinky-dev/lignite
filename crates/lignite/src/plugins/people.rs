//! The People plugin: the accounts that sign in to the router's file shares,
//! made and looked after from the console.
//!
//! An account is two things on the router: an entry in Samba's own list,
//! which holds the password as a hash and is what a file share checks, and a
//! system account of the same name, which Samba needs and which cannot log
//! in to anything. A password is handed to `smbpasswd` on its standard
//! input and kept nowhere else: not in the configuration, not in a file of
//! Lignite's, not in a log.
//!
//! The plugin keeps one small file of its own: which picture each person has
//! in the console, and which system accounts it made itself, so that removing
//! a person removes those and never an account that was already there.

use crate::sys::Sys;
use lignite_core::plugin::{ActionInfo, Answer, Call, Heading, Manifest, Nav, Request, PROTOCOL};
use lignite_core::validate::{Issue, Severity};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const ID: &str = "people";
pub const ADD: &str = "add";
pub const PASSWORD: &str = "password";
pub const REMOVE: &str = "remove";
pub const LOOK: &str = "look";
const STATE: &str = "/var/lib/lignite/people.json";
/// What the system account of a person made here says it is.
const COMMENT: &str = "Lignite file sharing";
/// The shortest and longest password taken. Windows stops at 127 characters.
pub const PASSWORD_MIN: usize = 8;
pub const PASSWORD_MAX: usize = 127;

pub fn manifest() -> Manifest {
    Manifest {
        id: ID.into(),
        name: "People".into(),
        summary: "Accounts for the file shares, made in the console: a name, a password and a face for each person who signs in.".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: PROTOCOL,
        program: None,
        nav: Nav { label: "People".into(), icon: "users".into(), parent: Some("sharing".into()), after: None },
        heading: Heading { title: "Who may come in.".into(), tagline: "The people who sign in to this router's file shares.".into() },
        settings: json!({}),
        zone_lists: vec![],
        status_secs: 5,
        actions: vec![
            ActionInfo { id: ADD.into(), label: "Add a person".into() },
            ActionInfo { id: PASSWORD.into(), label: "Change a password".into() },
            ActionInfo { id: REMOVE.into(), label: "Remove a person".into() },
            ActionInfo { id: LOOK.into(), label: "Change a picture".into() },
        ],
    }
}

// ---- what is kept --------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The console's word for the person's picture. It means nothing here.
    #[serde(skip_serializing_if = "Option::is_none")]
    look: Option<String>,
    /// The system account was made here, so removing the person removes it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    made: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    people: BTreeMap<String, Kept>,
}

fn state(sys: &Sys) -> State {
    sys.read(STATE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn keep(sys: &Sys, state: &State) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    sys.write(STATE, &format!("{text}\n"), 0o600).map(|_| ()).map_err(|e| format!("The list of people could not be saved ({e})."))
}

// ---- what is checked before anything is run ------------------------------------------------

/// A name for a person: a lowercase letter or underscore, then lowercase
/// letters, digits, dashes and underscores, 32 at most. It becomes a system
/// account, so it is held to what every system accepts.
pub fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_lowercase() || b == b'_') && name.len() <= 32 && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Why a password is not taken, if it is not.
pub fn password_problem(password: &str) -> Option<String> {
    let length = password.chars().count();
    if length < PASSWORD_MIN {
        return Some(format!("The password must be at least {PASSWORD_MIN} characters long."));
    }
    if length > PASSWORD_MAX {
        return Some(format!("The password can be {PASSWORD_MAX} characters at most."));
    }
    // It is handed over as a line of text, twice.
    if password.chars().any(char::is_control) {
        return Some("The password cannot contain line breaks or other control characters.".into());
    }
    None
}

/// The console's word for a picture: short, and nothing that could be anything else.
pub fn valid_look(look: &str) -> bool {
    !look.is_empty() && look.len() <= 32 && look.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// ---- Samba's list --------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub name: String,
    /// `ok`, `disabled`, or `no-password`.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// Removing the person also removes the system account, which was made for them.
    pub made: bool,
}

/// Reads `pdbedit -L -v`: one block per account, lines of `Key:   value`,
/// blocks set apart by a line of dashes. Computers' own accounts, whose
/// names end in `$`, are no people.
pub fn parse_accounts(text: &str) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = vec![];
    let mut name: Option<String> = None;
    let mut flags = String::new();
    let mut end = |name: &mut Option<String>, flags: &mut String| {
        if let Some(n) = name.take() {
            if !n.is_empty() && !n.ends_with('$') {
                out.push((n, if flags.contains('D') { "disabled" } else if flags.contains('N') { "no-password" } else { "ok" }));
            }
        }
        flags.clear();
    };
    for line in text.lines() {
        if line.starts_with("---") {
            end(&mut name, &mut flags);
            continue;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        match key.trim() {
            "Unix username" => {
                // A list without dashes between accounts still starts each with this line.
                end(&mut name, &mut flags);
                name = Some(value.trim().to_string());
            }
            "Account Flags" => flags = value.trim().trim_matches(|c| c == '[' || c == ']').to_string(),
            _ => {}
        }
    }
    end(&mut name, &mut flags);
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// The programs Samba brings, and the settings file they are pointed at
/// when it is not the system's own (tests keep Samba's list in a directory
/// of their own).
pub struct Samba<'a> {
    pub sys: &'a Sys,
    pub conf: Option<&'a str>,
}

impl Samba<'_> {
    fn args<'b>(&'b self, flag: &'b str, rest: &[&'b str]) -> Vec<&'b str> {
        let mut args = vec![];
        if let Some(conf) = self.conf {
            args.extend([flag, conf]);
        }
        args.extend(rest);
        args
    }

    /// Why nothing can be done yet, if nothing can: Samba is not installed.
    pub fn missing(&self) -> Option<String> {
        (!self.sys.has("smbpasswd") || !self.sys.has("pdbedit")).then(|| "Samba is not on this router yet. Switch on File sharing and apply; it is installed then, and people can be added here.".to_string())
    }

    pub fn list(&self) -> Result<Vec<Person>, String> {
        if let Some(why) = self.missing() {
            return Err(why);
        }
        let out = self.sys.run("pdbedit", &self.args("-s", &["-L", "-v"]));
        if !out.ok {
            return Err(format!("Samba's list of accounts could not be read: {}", out.reason()));
        }
        let kept = state(self.sys);
        Ok(parse_accounts(&out.stdout)
            .into_iter()
            .map(|(name, state)| {
                let k = kept.people.get(&name).cloned().unwrap_or_default();
                Person { name, state, look: k.look, made: k.made }
            })
            .collect())
    }

    fn set(&self, name: &str, password: &str, add: bool) -> Result<(), String> {
        // `-s`: read the password from standard input, twice, and say nothing of it.
        let rest: &[&str] = if add { &["-s", "-a", name] } else { &["-s", name] };
        let out = self.sys.run_input("smbpasswd", &self.args("-c", rest), Some(&format!("{password}\n{password}\n")));
        if out.ok {
            Ok(())
        } else {
            Err(format!("Samba did not take the password: {}", out.reason()))
        }
    }

    /// Makes a person: the system account if there is none of that name,
    /// then the entry in Samba's list with the password.
    pub fn add(&self, name: &str, password: &str, look: Option<&str>) -> Result<(), String> {
        check_name(name)?;
        if let Some(why) = password_problem(password) {
            return Err(why);
        }
        if look.is_some_and(|l| !valid_look(l)) {
            return Err("That is not one of the pictures.".into());
        }
        if self.list()?.iter().any(|p| p.name == name) {
            return Err(format!("There is already a person named {name}."));
        }
        let made = match account(self.sys, name) {
            Some(uid) if uid < 1000 || uid == 65534 => return Err(format!("{name} is an account the system itself uses, and cannot be a person here.")),
            Some(_) => false,
            None => {
                let out = self.sys.run("useradd", &["--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", "--comment", COMMENT, name]);
                if !out.ok {
                    return Err(format!("The account could not be made: {}", out.reason()));
                }
                true
            }
        };
        if let Err(why) = self.set(name, password, true) {
            if made {
                // Nothing half-made is left behind.
                self.sys.run("userdel", &[name]);
            }
            return Err(why);
        }
        let mut kept = state(self.sys);
        kept.people.insert(name.to_string(), Kept { look: look.map(str::to_string), made });
        keep(self.sys, &kept)
    }

    pub fn password(&self, name: &str, password: &str) -> Result<(), String> {
        check_name(name)?;
        if let Some(why) = password_problem(password) {
            return Err(why);
        }
        self.known(name)?;
        self.set(name, password, false)
    }

    /// Takes a person off Samba's list, and removes the system account if it
    /// was made for them.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        check_name(name)?;
        self.known(name)?;
        let out = self.sys.run("smbpasswd", &self.args("-c", &["-x", name]));
        if !out.ok {
            return Err(format!("Samba did not remove {name}: {}", out.reason()));
        }
        let mut kept = state(self.sys);
        let was = kept.people.remove(name).unwrap_or_default();
        keep(self.sys, &kept)?;
        if was.made {
            let out = self.sys.run("userdel", &[name]);
            if !out.ok {
                return Err(format!("{name} can no longer sign in, but the account made for them could not be removed: {}", out.reason()));
            }
        }
        Ok(())
    }

    fn known(&self, name: &str) -> Result<(), String> {
        if self.list()?.iter().any(|p| p.name == name) {
            Ok(())
        } else {
            Err(format!("There is no person named {name}."))
        }
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if valid_name(name) {
        Ok(())
    } else {
        Err("A name starts with a lowercase letter and goes on with lowercase letters, digits, - or _, up to 32 characters.".into())
    }
}

/// The number of the system account of that name, if there is one.
fn account(sys: &Sys, name: &str) -> Option<u32> {
    let out = sys.run("getent", &["passwd", name]);
    if !out.ok || out.skipped {
        return None;
    }
    out.stdout.lines().next()?.split(':').nth(2)?.parse().ok()
}

/// Which picture a person has in the console.
pub fn set_look(sys: &Sys, name: &str, look: &str) -> Result<(), String> {
    check_name(name)?;
    if !valid_look(look) {
        return Err("That is not one of the pictures.".into());
    }
    let mut kept = state(sys);
    kept.people.entry(name.to_string()).or_default().look = Some(look.to_string());
    keep(sys, &kept)
}

// ---- off the router: a household that is kept in the file alone ----------------------------

/// The demo console has no Samba. Its people are the ones in the plugin's
/// own file, which starts with a few, so adding and removing can be tried.
fn demo_state(sys: &Sys) -> State {
    if sys.exists(STATE) {
        return state(sys);
    }
    let person = |look: &str| Kept { look: Some(look.to_string()), made: true };
    State { people: BTreeMap::from([("ada".to_string(), person("thumbs")), ("grace".to_string(), person("shape-face")), ("linus".to_string(), person("moods")), ("backup".to_string(), Kept { look: None, made: false })]) }
}

fn demo_people(sys: &Sys) -> Vec<Person> {
    demo_state(sys).people.into_iter().map(|(name, k)| Person { name, state: "ok", look: k.look, made: k.made }).collect()
}

fn demo_action(sys: &Sys, action: &str, name: &str, password: Option<&str>, look: Option<&str>) -> Result<(), String> {
    check_name(name)?;
    let mut kept = demo_state(sys);
    match action {
        ADD => {
            if let Some(why) = password_problem(password.unwrap_or_default()) {
                return Err(why);
            }
            if kept.people.contains_key(name) {
                return Err(format!("There is already a person named {name}."));
            }
            kept.people.insert(name.to_string(), Kept { look: look.filter(|l| valid_look(l)).map(str::to_string), made: true });
        }
        PASSWORD => {
            if let Some(why) = password_problem(password.unwrap_or_default()) {
                return Err(why);
            }
            if !kept.people.contains_key(name) {
                return Err(format!("There is no person named {name}."));
            }
        }
        REMOVE => {
            if kept.people.remove(name).is_none() {
                return Err(format!("There is no person named {name}."));
            }
        }
        _ => {
            let Some(look) = look.filter(|l| valid_look(l)) else { return Err("That is not one of the pictures.".into()) };
            kept.people.entry(name.to_string()).or_default().look = Some(look.to_string());
        }
    }
    keep(sys, &kept)
}

// ---- answering -----------------------------------------------------------------------------

fn sys_for(request: &Request) -> Sys {
    Sys::new(request.facts.root.as_ref().map(PathBuf::from), true)
}

fn report(request: &Request) -> serde_json::Value {
    let sys = sys_for(request);
    let limits = json!({ "passwordMin": PASSWORD_MIN, "passwordMax": PASSWORD_MAX });
    if request.facts.demo {
        return json!({ "ready": true, "problem": null, "people": demo_people(&sys), "limits": limits });
    }
    match (Samba { sys: &sys, conf: None }).list() {
        Ok(people) => json!({ "ready": true, "problem": null, "people": people, "limits": limits }),
        Err(why) => json!({ "ready": false, "problem": why, "people": [], "limits": limits }),
    }
}

fn act(request: &Request) -> Result<(), String> {
    let action = request.action.as_str();
    if ![ADD, PASSWORD, REMOVE, LOOK].contains(&action) {
        return Err(format!("The People plugin has no action named {action}."));
    }
    let text = |key: &str| request.args.get(key).and_then(|v| v.as_str());
    let name = text("name").ok_or("Say who.")?;
    let sys = sys_for(request);
    if request.facts.demo {
        return demo_action(&sys, action, name, text("password"), text("look"));
    }
    if request.facts.root.is_some() {
        return Err("People are only looked after on a real router, not on a directory standing in for one.".into());
    }
    let samba = Samba { sys: &sys, conf: None };
    match action {
        ADD => samba.add(name, text("password").ok_or("A person needs a password.")?, text("look")),
        PASSWORD => samba.password(name, text("password").ok_or("Say what the new password is.")?),
        REMOVE => samba.remove(name),
        _ => set_look(&sys, name, text("look").ok_or("Say which picture.")?),
    }
}

pub fn answer(request: &Request) -> Answer {
    match request.call {
        Call::Plan => {
            // People are made and removed at once, not by applying a configuration: the plugin asks nothing of one.
            let mut answer = Answer::default();
            if request.enabled && !request.config.samba.enabled {
                answer.issues.push(Issue { severity: Severity::Warning, path: format!("plugins.{ID}"), message: "People is switched on but File sharing is not, so there is nothing for anyone to sign in to.".into() });
            }
            answer
        }
        Call::Status => Answer { status: report(request), ..Answer::default() },
        Call::Action => match act(request) {
            Ok(()) => Answer::default(),
            Err(e) => Answer { error: Some(e), ..Answer::default() },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lignite_core::plugin::Facts;
    use lignite_core::Config;
    use serde_json::Value;

    const LISTED: &str = "---------------\nUnix username:        alice\nNT username:          \nAccount Flags:        [U          ]\nUser SID:             S-1-5-21-1-2-3-1000\nPrimary Group SID:    S-1-5-21-1-2-3-513\nFull Name:            \nHome Directory:       \\\\router\\alice\nHomeDir Drive:        \nLogon Script:         \nProfile Path:         \\\\router\\alice\\profile\nDomain:               ROUTER\nAccount desc:         \nWorkstations:         \nMunged dial:          \nLogon time:           0\nLogoff time:          never\nKickoff time:         never\nPassword last set:    Tue, 29 Dec 2026 10:11:12 CST\nPassword can change:  Tue, 29 Dec 2026 10:11:12 CST\nPassword must change: never\nLast bad password   : 0\nBad password count  : 0\nLogon hours         : FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF\n---------------\nUnix username:        zed\nAccount Flags:        [DU         ]\n---------------\nUnix username:        guest_in\nAccount Flags:        [NU         ]\n---------------\nUnix username:        laptop$\nAccount Flags:        [W          ]\n";

    #[test]
    fn sambas_list_is_read_without_its_computers() {
        assert_eq!(parse_accounts(LISTED), [("alice".to_string(), "ok"), ("guest_in".to_string(), "no-password"), ("zed".to_string(), "disabled")]);
        assert!(parse_accounts("").is_empty() && parse_accounts("No accounts.\n").is_empty());
        // Without the lines of dashes, each account still starts with its name.
        assert_eq!(parse_accounts("Unix username: a\nAccount Flags: [U ]\nUnix username: b\nAccount Flags: [DU ]\n"), [("a".to_string(), "ok"), ("b".to_string(), "disabled")]);
    }

    #[test]
    fn names_passwords_and_pictures_are_checked_before_anything_is_run() {
        for good in ["alice", "_svc", "a", "bob-2", "x_y"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "Alice", "2fast", "-dash", "a b", "a;b", "root$", "@staff", "ünï", &"a".repeat(33)] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(password_problem("correct horse").is_none());
        assert!(password_problem("pässwörd").is_none(), "eight characters, however many bytes");
        assert!(password_problem("short").unwrap().contains("at least 8"));
        assert!(password_problem(&"x".repeat(128)).unwrap().contains("127"));
        assert!(password_problem("two\nlines ok").unwrap().contains("line breaks"));
        assert!(valid_look("shape-face") && !valid_look("") && !valid_look("../x") && !valid_look("<svg>"));
    }

    fn request(root: &std::path::Path, call: Call, action: &str, args: Value, demo: bool) -> Request {
        let mut config = Config::demo();
        config.samba.enabled = true;
        Request { protocol: PROTOCOL, call, enabled: true, config, settings: json!({}), facts: Facts { root: Some(root.display().to_string()), demo, ..Facts::debian() }, action: action.into(), args }
    }

    #[test]
    fn the_demo_household_can_be_changed_and_keeps_no_password() {
        let root = std::env::temp_dir().join(format!("lignite-people-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let names = |root: &std::path::Path| -> Vec<String> {
            let status = answer(&request(root, Call::Status, "", Value::Null, true)).status;
            assert_eq!(status["ready"], true);
            status["people"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(names(&root), ["ada", "backup", "grace", "linus"]);
        let press = |action: &str, args: Value| answer(&request(&root, Call::Action, action, args, true)).error;
        assert_eq!(press(ADD, json!({ "name": "margaret", "password": "a long secret", "look": "rings" })), None);
        assert!(press(ADD, json!({ "name": "margaret", "password": "a long secret" })).unwrap().contains("already"));
        assert!(press(ADD, json!({ "name": "Bad Name", "password": "a long secret" })).unwrap().contains("lowercase"));
        assert!(press(ADD, json!({ "name": "tim", "password": "short" })).unwrap().contains("at least 8"));
        assert!(press(ADD, json!({ "password": "a long secret" })).unwrap().contains("who"));
        assert_eq!(press(PASSWORD, json!({ "name": "ada", "password": "another secret" })), None);
        assert!(press(PASSWORD, json!({ "name": "nobody", "password": "another secret" })).unwrap().contains("no person"));
        assert_eq!(press(LOOK, json!({ "name": "ada", "look": "marbles" })), None);
        assert!(press(LOOK, json!({ "name": "ada", "look": "<script>" })).unwrap().contains("pictures"));
        assert_eq!(press(REMOVE, json!({ "name": "linus" })), None);
        assert!(press("format-disk", json!({ "name": "ada" })).unwrap().contains("no action"));
        assert_eq!(names(&root), ["ada", "backup", "grace", "margaret"]);
        // What is kept: pictures and who was made here. No password, in any form.
        let kept = std::fs::read_to_string(root.join("var/lib/lignite/people.json")).unwrap();
        assert!(kept.contains("\"margaret\"") && kept.contains("\"marbles\"") && !kept.contains("secret"), "{kept}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(root.join("var/lib/lignite/people.json")).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn on_a_stand_in_directory_nothing_real_is_touched() {
        let root = std::env::temp_dir().join(format!("lignite-people-root-{}", std::process::id()));
        let refused = answer(&request(&root, Call::Action, ADD, json!({ "name": "tim", "password": "a long secret" }), false)).error.unwrap();
        assert!(refused.contains("real router"), "{refused}");
        assert!(!root.exists());
    }

    #[test]
    fn it_asks_nothing_of_a_configuration_but_says_when_there_is_nothing_to_sign_in_to() {
        let root = std::path::PathBuf::from("/nonexistent");
        let mut r = request(&root, Call::Plan, "", Value::Null, false);
        assert_eq!(answer(&r), Answer::default());
        r.config.samba.enabled = false;
        let said = answer(&r);
        assert_eq!(said.issues.len(), 1);
        assert!(said.issues[0].message.contains("File sharing is not") && said.issues[0].severity == Severity::Warning);
        assert!(said.files.is_empty() && said.services.is_empty() && said.packages.is_empty() && said.firewall.is_empty());
        r.enabled = false;
        assert_eq!(answer(&r), Answer::default());
    }
}
