# Lignite plugins

A plugin adds one capability to the router and one page to the console. It is
switched on under **System → Plugins**; its page then appears in the left
navigation, in the place the plugin names. Tor is a plugin that ships with
Lignite. Others can be written by anyone and installed without rebuilding
Lignite.

This document is for people writing one. `crates/lignite/examples/plugin_hello.rs`
is a complete, small plugin to start from.

## What a plugin is

A folder under `/usr/local/lib/lignite/plugins/`, named after the plugin,
holding:

* `plugin.json`, the manifest;
* one program, named in the manifest.

**The program must be a compiled native executable** (ELF, for the router's
processor). Scripts and anything that needs a language runtime are refused and
never run. A statically linked program is best: one that uses the system's
shared libraries is accepted, with a note on the Plugins page, because it may
stop working after an upgrade or on another distribution.

**A plugin is trusted as much as Lignite itself.** Its program runs as root.
Nothing checks who wrote a plugin; there is no signing yet. The native-program
rule keeps interpreters off the router and plugins quick to start. It is not a
safety barrier.

Plugins that ship with Lignite live inside the `lignite` binary, but are
reached exactly the same way: Lignite starts itself as `lignite plugin-run ID`
and exchanges the same JSON. Nothing a shipped plugin does is unavailable to
any other.

## The manifest

```json
{
  "id": "hello",
  "name": "Hello",
  "summary": "One sentence for the Plugins page.",
  "version": "1.0.0",
  "protocol": 1,
  "program": "hello",
  "nav": { "label": "Hello", "icon": "activity", "parent": "system", "after": "plugins" },
  "heading": { "title": "Hello, router.", "tagline": "The line under the title." },
  "settings": { "greeting": "Hello", "networks": [] },
  "zoneLists": ["networks"],
  "statusSecs": 10,
  "actions": [{ "id": "wave", "label": "Wave" }]
}
```

| Field | Meaning |
|---|---|
| `id` | A lowercase letter, then lowercase letters, digits and dashes. Must be the folder's name. It is also the plugin's key under `plugins` in the configuration. |
| `protocol` | `1`. A plugin naming another version is not run. |
| `program` | The executable's file name, inside the folder. |
| `nav.parent` | The navigation item the page sits under; leave out for the top level. |
| `nav.after` | The sibling the page follows; leave out to go last. |
| `nav.icon` | One of `venetian-mask`, `shield`, `globe`, `network`, `folder`, `drive`, `wifi`, `key`, `activity`. Anything else gets a generic icon. |
| `settings` | The settings a newly switched-on plugin starts with. |
| `zoneLists` | Names of settings that are lists of network names. The console keeps them right when a network is renamed or removed. |
| `statusSecs` | How often the console may ask for `status`. `0`: the plugin has none. |
| `actions` | Buttons on the plugin's page. |

Navigation items a plugin can name: `overview`, `firewall`, `networks`, `dns`,
`vpn`, `ids`, `sharing`, `drives`, `portal`, `system`, `plugins`, and the `id`
of any other plugin. The navigation is two levels deep. A plugin that names a
parent that is not there, or one that is itself a child, is shown at the end
of the top level, and the Plugins page says why.

## The conversation

Lignite starts the program once per request, with a cleared environment
(`PATH`, `LANG` and `LIGNITE_PLUGIN`, the plugin's id) and the plugin's folder
as the working directory. It writes one request to standard input and reads
one answer from standard output, both JSON. Anything on standard error goes to
the router's journal. A non-zero exit, no answer within ten seconds (thirty
for an action), or an answer that is not valid, counts as a failure.

A program started by Lignite must not run `lignite` commands that check or
apply a configuration: Lignite refuses to ask plugins from inside one.

### Request

```json
{
  "protocol": 1,
  "call": "plan",
  "enabled": true,
  "config": { "version": 2, "networks": [ ... ], "plugins": { ... }, ... },
  "settings": { "greeting": "Hello", "networks": ["LAN"] },
  "facts": { "demo": false, "os": "debian", "arch": "x86-64", "family": "debian",
             "accounts": { "resolver": "unbound", "tor": "debian-tor" }, "units": { "tor": "tor@default.service" } },
  "action": "wave"
}
```

`config` is the whole configuration being checked or applied (see
[API.md](API.md#config)); `settings` is this plugin's own part of it.
`facts.root` is set when Lignite is working on a directory instead of the real
filesystem; `facts.demo` when the console is showing made-up data. `facts.os`
is the system underneath (`debian`, `raspberry-pi-os`, `arch`, or `other` for
one Lignite does not recognise) and `facts.arch` the machine (`x86-64`,
`arm64`, `arm`, or the kernel's own name for anything else). `facts.family`
says whose ways the system follows, `debian` (also Raspberry Pi OS) or `arch`:
package, service and account names differ between the two, and a plugin that
installs or starts anything should go by it. The packages a plugin lists are
installed under the names it gives, so it names them as that family does.
`facts.accounts` and `facts.units` give the system's names for the few
accounts and services of the core's that a plugin may need. A plugin's `status` and `action` may each take 30
seconds at most; work that takes longer has to be started and left running, the
way the Operating system plugin starts its package job as a unit of its own.
An action may take arguments: whatever JSON the console posts with it arrives
as `args`. The People plugin's actions take a name and a password that way.

### `plan`

"What does this configuration need from you?" It is asked every time a
configuration is checked, previewed or applied, so it must be quick, must not
touch the system, and must answer the same for the same request. Lignite may
reuse an earlier answer to the same request.

```json
{
  "issues":   [{ "severity": "error", "path": "plugins.hello.settings.port", "message": "..." }],
  "effects":  { },
  "firewall": [{ "kind": "open", "zones": ["LAN"], "port": 8089, "protocol": "tcp", "label": "hello" }],
  "files":    [{ "path": "/etc/hello/hello.conf", "content": "...", "mode": 420 }],
  "services": [{ "unit": "hello.service", "wanted": true }],
  "packages": [{ "program": "hello", "packages": ["hello"] }],
  "checks":   [{ "program": "hello", "file": "/etc/hello/hello.conf", "args": ["--check", "{file}"] }]
}
```

Every part is optional.

* **issues**: errors stop the configuration from being applied; warnings are
  shown at review. `path` points into the configuration.
* **files**: written at apply, with the given mode (default `0644`).
* **services**: systemd units to have running or stopped. `first: true` starts
  one before the core's own services. `ifInstalled: "program"` leaves the unit
  alone unless that program exists. A service is restarted when one of the
  plugin's files changed.
* **packages**: distribution packages to install unless `program` is already
  there.
* **checks**: a program to run on a copy of one of the plugin's files before
  anything is applied. `{file}` is the copy; `{dir}` a scratch directory.

**When the plugin is switched off** (`enabled: false`) it is still asked to
plan, so it can name services to stop. Everything else in its answer is
ignored.

### `status` and `action`

`status` answers `{"status": { ... }}` with whatever the plugin's page should
show. `action` is one of the manifest's buttons, named in `action`. Either may
answer `{"error": "..."}` instead. Unlike `plan`, these may look at the system.

## The firewall

**A plugin never writes firewall rules.** It says what it needs, in the terms
below, and Lignite writes the rules, puts them in the right place among its
own, and lists them on the console's Firewall page. A plugin therefore needs to
know nothing about how Lignite's ruleset is laid out, and that layout can
change without breaking it.

| `kind` | Fields | Meaning |
|---|---|---|
| `open` | `zones`, `port`, `protocol` (`tcp`, `udp`, `both`), `label` | Let these networks reach a port on the router. On a guest-portal network only signed-in guests may. |
| `redirect` | `zones`, `traffic`, `port`, `comment` | Send some of these networks' traffic to a port on the router instead. |
| `noDirectInternet` | `zones`, `comment` | Nothing from these networks is routed to the internet, IPv6 included. What a redirect took is unaffected; the router's other networks stay reachable, subject to the rules. |
| `lockRouterEgress` | `port`, `exempt` (`[{account, comment}]`), `ntp`, `redirectComment`, `comment` | The router's own TCP connections to the internet go to a local port; nothing else leaves it except the named accounts' connections, DHCP, VPN tunnels and, with `ntp`, time synchronisation. Only one plugin can ask for this. |

`traffic` for a redirect is one of `{"what": "dns"}` (every DNS question,
those put to the router included), `{"what": "dnsElsewhere"}` (questions put
to other resolvers), `{"what": "tcpTo", "net": "10.192.0.0/10"}`, or
`{"what": "internetTcp"}` (TCP not bound for the router, its networks, or
private and reserved ranges).

`zones` are names of local networks or VPN tunnels; an upstream network is
refused. `label` and the comments end up in the ruleset as rule comments: they
may not contain a double quote, a backslash or a control character.

This list is short on purpose. It holds what the plugins written so far have
needed, and grows when a plugin needs something it cannot say. A plugin that
needs more is a reason to add a kind, not to write rules around Lignite.

## Effects

Ways a plugin changes how the core itself behaves:

| Field | Meaning |
|---|---|
| `dnsUpstream` | The router's DNS server asks this local port instead of the router's own resolver, which is switched off. One plugin only. |
| `routerResolver` | The router's own lookups go to this address. One plugin only. |
| `ipv6Off` | IPv6 is not used at all. The text is shown as the reason. |
| `noIpv6Zones` | Networks that take no part in IPv6, and whose devices may not reach the router's services over it. |

## When a plugin fails

A plugin that is switched on and cannot be used (its program is missing, is not
a native executable, crashes, is too slow, or answers something Lignite will
not act on) is an error in the configuration. Nothing is previewed or applied
until it is fixed or the plugin is switched off: a ruleset generated without a
plugin's part could let out exactly what the plugin was there to hold.

A plugin that is switched off and cannot be used is listed on the Plugins page
with the reason, and otherwise ignored.

## The page

A plugin that ships with Lignite has its page built into the console. Any
other plugin gets a plain page for now: its summary, what `status` reports,
and its buttons. It runs with the settings in its manifest unless they are
changed in the configuration file. Pages described by a manifest, with
settings forms, are planned.

## Trying one

```bash
lignite plugins                 # what is installed, and anything wrong with it
lignite plugins enable hello    # nothing changes until `lignite apply`
lignite check                   # the plugin's own errors and warnings are included
lignite render --out /tmp/out   # see the files and rules it leads to
```
