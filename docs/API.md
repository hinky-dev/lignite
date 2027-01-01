# Lignite management API

The daemon (`lignite daemon`) serves the web console and this JSON API on one
HTTPS port (default `8443`). All request and response bodies are JSON with
camelCase keys. Authentication is a session cookie (`lignite_session`,
HttpOnly, SameSite=Strict) obtained from `POST /api/login`. Every mutating
request must carry the header `X-Lignite: 1` (CSRF guard). Unauthenticated
requests get `401 {"error":"unauthenticated"}`. Other failures are
`4xx/5xx {"error": "<message>"}`.

In `--demo` mode there is no login (the session is always authenticated),
nothing is written outside the `--root` directory and no system command runs.

## Session

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/session` | | `{authenticated, demo, version, hostname}` |
| POST | `/api/login` | `{password}` | `{ok:true}` or 401 |
| POST | `/api/logout` | | `{ok:true}` |

## Configuration

The whole router is one document, `Config` (see below).

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/config` | | `{config, generation, applied, pendingConfirm}` |
| POST | `/api/validate` | `{config}` | `{issues}` |
| POST | `/api/preview` | `{config}` | `{issues, files:[{path, content}]}` — exactly what would be written |
| POST | `/api/apply` | `{config, confirmSeconds?}` | `{ok, issues, generation, confirmSeconds, log}`; `422` with `issues` when validation fails |
| POST | `/api/confirm` | | `{ok}` — keep the applied configuration |
| POST | `/api/rollback` | | `{ok, generation, log}` — return to the previous generation now |

* `generation`: number of the configuration on disk (`null` before the first save).
* `applied`: `false` until a configuration has been activated on this machine.
* `pendingConfirm`: `null` or `{secondsLeft, previousGeneration}`. A
  `previousGeneration` of `0` means the network setup that existed before
  Lignite was first activated.
* `Issue`: `{severity: "error"|"warning", path, message}`. `path` is a JSON-ish
  pointer such as `rules[2].port`.

**Apply is commit-confirm.** After `/api/apply` the new configuration is live,
but unless `/api/confirm` arrives within `confirmSeconds` (default 90) the
daemon restores the previous generation. The console should show a countdown
and call `/api/confirm` when the administrator clicks "Keep changes"; reaching
the API at all proves the change did not lock them out.

## Observed state

| Method | Path | Response |
|---|---|---|
| GET | `/api/status` | see `Status` |
| GET | `/api/history` | `{stepSecs, points: HourPoint[]}` — the last hour of upstream traffic, load and memory, one point per `stepSecs` (30); kept in memory, so it starts afresh with the service. `HourPoint`: `{time, rxBps, txBps, rxPeakBps, txPeakBps, load1, memUsedKb, swapUsedKb}`, where `time` is when its half minute began, the rates are its average and its highest two-second reading, and the rest are averages |
| GET | `/api/interfaces` | `{interfaces:[{name, driver, mac, speedMbps, up, enabled, wireless}]}` — every hardware network port, used or not. `wireless` marks a Wi-Fi interface, which can only be an upstream network. `enabled` is false for a port no network uses (it is switched off, so `up` says nothing about its cable). VLANs and tunnels are not listed. |
| GET | `/api/firewall/counters` | `{rules:{[ruleId]:{packets, bytes}}}` |
| GET | `/api/firewall/ruleset` | `{text}` — the live `nft list table inet lignite` |
| GET | `/api/dns/stats` | see `DnsStats` |
| POST | `/api/dns/refresh` | `{ok, entries, lists:[{url, entries, error}]}` — re-download blocklists |
| GET | `/api/ids/alerts` | `{alerts:[{time, signature, category, severity, source, destination, sourceAddress, destinationAddress, destinationPort?, protocol, action, network}]}` — `source` and `destination` are for reading (`address:port`); the two addresses and the port that was connected to are also given by themselves. `network` names the local network either address belongs to (by IPv4 range, or by the IPv6 block the network holds now), `A → B` between two of them, else the network Suricata captured it on; null when none applies |
| GET | `/api/vpn/status` | `{tunnels:[{name, interface, publicKey, listenPort, peers:[{publicKey, endpoint, latestHandshake, rxBytes, txBytes}]}]}` |
| POST | `/api/vpn/keypair` | `{privateKey, publicKey}` — for a new client; the private key is not stored |
| GET | `/api/portal/sessions` | `{sessions:[{address, secondsLeft}]}` |
| POST | `/api/portal/revoke` | body `{address}` → `{ok}` |

```ts
type Status = {
  system: {hostname: string; version: string; uptimeSecs: number;
           load1: number; load5: number; load15: number; cpuCount: number;
           memTotalKb: number; memAvailableKb: number;
           swapTotalKb: number; swapFreeKb: number};
  interfaces: Array<{zone: string; kind: 'wan'|'lan'|'vpn'; ifname: string;
           present: boolean; up: boolean; speedMbps: number|null; mac: string|null;
           addresses: string[];
           addresses6: string[];                // public IPv6 addresses; empty when off or none yet
           rxBytes: number; txBytes: number;
           rxBps: number; txBps: number;        // Bps = bits per second
           defaultMetric?: number}>;            // metric of the default route through it now, when there is one
  services: Array<{unit: string; wanted: boolean; active: boolean}>;
  leases: Array<{mac: string; address: string; hostname: string|null;
           expires: number; zone: string|null}>; // expires = unix seconds
  history: Array<{time: number; rxBps: number; txBps: number}>; // WAN, newest last
  apply: {generation: number|null; applied: boolean;
          pendingConfirm: null | {secondsLeft: number; previousGeneration: number}};
};

type DnsStats = {
  blocking: boolean; queryLog: boolean;
  listEntries: number;            // domains currently blocked
  total: number; blocked: number; // since the daemon started
  topDomains: Array<{name: string; count: number}>;
  topBlocked: Array<{name: string; count: number}>;
  topClients: Array<{name: string; count: number}>;
  recent: Array<{time: number; client: string; domain: string; blocked: boolean}>;
  lists: Array<{url: string; entries: number; updated: number|null; error: string|null}>;
};
```

## Live connection

`GET /api/live` upgrades to a WebSocket over which the router sends observed
state as it changes, so that a client need not ask for it repeatedly. It
needs the session cookie, and a browser's `Origin` must be the console's own
(`403` otherwise). Messages are JSON text in both directions.

A topic is the answer of one `GET` request, under these names:

| Topic | The same as |
|---|---|
| `status` | `/api/status` |
| `history` | `/api/history` |
| `interfaces` | `/api/interfaces` |
| `counters` | `/api/firewall/counters` |
| `dnsStats` | `/api/dns/stats` |
| `alerts` | `/api/ids/alerts` |
| `vpnStatus` | `/api/vpn/status` |
| `portalSessions` | `/api/portal/sessions` |
| `accounts` | `/api/system/accounts` |
| `s3Status` | `/api/s3/status` |
| `ddnsStatus` | `/api/ddns/status` |
| `mediaStatus` | `/api/media/status` |
| `shareOwners` | `/api/samba/owners` |
| `devices` | `/api/devices` |
| `plugins` | `/api/plugins` |
| `pluginStatus` | `/api/plugins/status` |
| `drives` | `/api/drives` |
| `systemPorts` | `/api/system/ports` |
| `trafficStatus` | `/api/traffic/status` |
| `services` | `/api/system/services` |
| `updateProgress` | `/api/update/progress` |

From the client:

| Message | Meaning |
|---|---|
| `{"watch": ["status", "drives"]}` | The topics wanted from now on, replacing the previous list. Each newly watched topic is sent at once. Unknown names are ignored; `[]` stops everything. |
| `{"refresh": ["drives"]}` | Work these out now and send them to this connection, changed or not. |

From the router:

| Message | Meaning |
|---|---|
| `{"topic": "drives", "data": …}` | The topic's value, when watched and whenever it changes. |
| `{"topic": "drives", "error": "…", "status": 500}` | The request it stands for failed. |
| `{"closed": "unauthenticated"}` | The session ended; the connection closes after this. |

A topic is worked out only while some connection watches it. `drives` is
prompted by the kernel's block-device events, `systemPorts` by its USB,
network-device and display events, `status` by each traffic
sample, `history` by each half minute it completes, `updateProgress` by each
step, and every topic by a successful
`POST` that can change it. The others are looked at every 5 to 10 seconds
(`accounts`: 60) while watched, and sent only when they differ.

## S3-backed shares

A share with an `s3` section stores its files in a bucket. Its access key is
**not** part of `Config`: it is stored on the router, readable by root only,
and no endpoint returns it.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/s3/status` | | `{shares:[{share, bucket, prefix, credentials, keyHint, mounted, state, bufferedBytes, waitingUploads}]}` |
| POST | `/api/s3/credentials` | `{share, accessKeyId, secretAccessKey}` | `{ok, mounted}` — stored at once, independent of any draft |
| POST | `/api/s3/credentials/delete` | `{share}` | `{ok, removed}` |
| POST | `/api/s3/test` | `{share: Share}` | `{ok, message}` or `409 {error}` — lists the bucket with the stored key, without mounting |

`keyHint` is the last four characters of the key ID. `waitingUploads` counts
files saved to the share that have not reached the bucket yet; until then they
exist only on the router. `mounted` in `/api/s3/credentials` is true when the
share is already applied and its bucket was (re)connected with the new key.

## Dynamic DNS

Names kept pointed at the router's upstream address by `ddclient`. The
configuration (`ddns`) names accounts and hostnames; the password or token of
each account is stored apart from it on the router
(`/etc/lignite/secrets/ddns`, root only) and is never returned.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/ddns/status` | | `{installed, active, interface, stored: string[], hosts: [{host, entry, ipv4, ipv6, result, updated}]}` — `stored`: ids of accounts with a password or token; `result`: ddclient's word for the last attempt (`good`, `badauth`, `nohost`, …); `updated`: Unix seconds of the last accepted update |
| POST | `/api/ddns/secret` | `{id, secret}` | `{ok, restarted}` — stored at once, independent of any draft; `400` if it is empty, over 256 characters, or contains a space, `'` or `\` |
| POST | `/api/ddns/secret/delete` | `{id}` | `{ok, removed}` |
| GET | `/api/wifi/status` | | `{installed, radios: [{interface, accessPoint, band24, band5}], accessPoints: [{network, interface, id, ssid, state, stations}], stored: [id], country}` — `radios`: the machine's Wi-Fi interfaces and whether each can run an access point (`null` when it could not be asked); `state`: `running`, `starting`, `stopped`, `failed`, `no-passphrase` or `no-interface`; `stations`: devices joined now; `stored`: the ids that have a passphrase stored, never the passphrases; `country`: the radio rules in force now. Also the live topic `wifiStatus` |
| POST | `/api/wifi/passphrase` | `{id, passphrase}` | `{ok, restarted}` — stored at once, independent of any draft, and never returned; a running access point is restarted with it; `400` unless it is 8 to 63 characters of plain ASCII with no space at either end |
| POST | `/api/wifi/passphrase/delete` | `{id}` | `{ok, removed}` — the access point stops |
| POST | `/api/ddns/refresh` | | `{ok}` or `409 {error}` — restarts the updater, which checks every name at once |

A stored secret that no account names is removed at the first apply more than
a day after it was stored.

## Shares that act as their folder's owner

A share with `asOwner` checks who signs in as usual and then has Samba read
and write as the owner of the share's folder. Who that is cannot be said from
the configuration, so it is kept apart from it: one file per share under
`/var/lib/lignite/samba`, which Samba's settings include, written when a
configuration is applied and when a drive is mounted.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/samba/owners` | | `{owners: [{share, state, user, group, present}]}` — one entry per share with `asOwner`. `state`: `acting` (as `user` and `group`), `unknown` (the folder has never been there to look at), `root` (the folder is root's, which is never acted as) or `failed` (no account could be made for the owner's number); in the last three the share acts as whoever signs in. `present`: the folder is there now; when false, `user` and `group` are what it had when last seen. Also the live topic `shareOwners`. |

## Media server

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/media/status` | | `{installed, active, folders: [{path, state}]}` — `state`: `ok`, `missing`, `unreadable` (by the account `minidlna`) or `unknown` (not installed yet, or under `/home`, which the service cannot see) |
| POST | `/api/media/rescan` | | `{ok}` or `409 {error}` — restarts MiniDLNA, which goes through every folder again |

## Traffic history

The history of connections through the router (see "Traffic history" in the
README). Recording follows `traffic.enabled` in the configuration; what was
recorded can be asked about whether or not recording is on.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/traffic?from=&to=&device=&network=&country=&site=&owner=&dir=&limit=` | | `Summary`. `from`, `to`: seconds since 1970 (`to` left out: now). `device`: a hardware address or an address. `country`: two letters. `site`: part of a name. `owner`: a network (AS) number. `dir`: `out`, `in` or `local`. `limit`: single connections to list (200; at most 1000) |
| GET | `/api/traffic/status` | | `{enabled, collecting, problem, connections, open, oldest, newest, memoryBytes, roomFor, days, names, events, unread, geo: {loaded, month, updated, error, countries, networks}}` |
| POST | `/api/traffic/clear` | | `{ok}` — forgets everything, in memory and on disk |
| POST | `/api/traffic/tables` | | `{ok, month}` — downloads the tables of countries and companies now; `502 {error}` when that fails |

`Summary`: `{from, to, bucketSecs, connections, open, bytesOut, bytesIn,
unnamed, timeline: [{time, connections, bytesOut, bytesIn}], devices: Top[],
countries: Top[], sites: Top[], owners: Top[], flows: Flow[]}`. Bytes are
from the local machine's side: `bytesOut` is what it sent. `timeline` has
about a hundred steps of `bucketSecs`; a connection is counted in the step it
ended in. The four lists hold the fifteen busiest by bytes; countries, sites
and owners leave out connections between local networks. `unnamed` counts
connections with no site name. `Top`: `{key, label, connections, bytesOut,
bytesIn}` — `key` is a hardware address (or an address), a country code, a
site, or a network number; `label` is the company's name for an owner. An
empty `key` stands for "not known". `Flow`: `{end, secs, open, device, local,
remote, port, proto, dir, network, name, site, country, owner, ownerName,
bytesOut, bytesIn}` — newest first, open connections before the rest;
`port` is the port that was connected to and `proto` the IP protocol number.

## Services

The services Lignite runs on this router and has in use. Nothing else can be
named.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/system/services` | | `{services: [{unit, name, what, state, since, caution, action}]}` — `state`: `running`, `starting`, `stopped`, `failed` or `missing` (the system has no such unit); `since`: when it last started, in seconds since 1970, while running; for the firewall, `state` says whether Lignite's rules are in the kernel (its unit only loads them and ends, and on Arch then counts as stopped), and `since` when they were last loaded; `caution`: what a restart interrupts, when that is worth asking about first; `action`: `restart`, or `reload` for the firewall |
| POST | `/api/system/services/restart` | `{unit}` | `{ok, unit, done}` — `400` for a unit that is not on the list, `500 {error}` when the system could not restart it. The firewall's rules are loaded again as applying does it. Restarting `lignite.service` answers first and then ends the connection |

## The sockets on the router's case

Read from what the kernel publishes under `/sys`; nothing is probed. A USB 3
socket is two kernel ports (one on the controller's USB 2 hub, one on its
USB 3 hub) and is one socket here. Ports the firmware marks as wired inside
the case or as leading nowhere are not sockets. Where a socket is on the case
comes from the administrator (`/var/lib/lignite/ports.json`, with the model
it was said about), else from the firmware, unless most sockets share the
firmware's answer, which is then taken to mean "not filled in".

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/system/ports` | | `{ports: {model, usb: UsbSocket[], network: NetSocket[], video: VideoSocket[], internal: UsbDevice[]}, panels: string[]}` |
| POST | `/api/system/ports/place` | `{id, panel}` | `{ok, id, panel}` — `panel` is one of `panels` (`front`, `back`, `left`, `right`, `top`), or `null` to forget. `400` for a socket this computer does not have |

`UsbSocket`: `{id, ports: string[], maxMbps, panel, placedBy, device}` — `id`
is the kernel's name for the socket's slower port (`usb1-port3`); `maxMbps`
is the controller's limit, which is one figure for all its USB 3 ports;
`placedBy` is `you`, `firmware` or `null`. `UsbDevice`: `{path, name, vendor,
speedMbps, kind, interfaces: string[], behind: UsbDevice[], fasterElsewhere}`
— `kind`: `hub`, `storage`, `network`, `wireless`, `camera`, `printer`,
`keyboard`, `mouse`, `input`, `audio`, `other`; `behind` is what is plugged
into a hub; `fasterElsewhere` marks a drive or network adapter running at
USB 2 speed that reports a newer USB version. `NetSocket`: `{id: "net:<name>",
name, driver, socket, card, speedMbps, up, enabled, panel, placedBy}` —
`socket` is `rj45`, `sfp` or `null`; radios and USB adapters are not listed
(an adapter is the `device` of its USB socket). `VideoSocket`: `{id:
"video:<connector>", kind, connected, panel, placedBy}`.

## Attached drives

Drives plugged into the router, apart from the one it runs from. Nothing here
is part of the configuration: mounting happens at once, and what is
remembered (`/var/lib/lignite/drives.json`) is the folder each drive was
mounted at, keyed by the drive's own identifier. A passphrase is used once
and stored nowhere.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/drives` | | `{volumes: Volume[], roots: string[]}` — `roots`: the folders a drive may be mounted under. A mounted volume's `users` are the services with a share or media folder on it: `[{unit, name, because: string[]}]` |
| POST | `/api/drives/mount` | `{device, destination?, passphrase?, readOnly?}` | `{ok, volume, restarted: string[], problems: string[]}` — unlocks first when the volume is locked. `destination` and `readOnly` default to what is remembered. Errors carry `{error, code}`: `404 gone` (no such drive), `409 refused` (already mounted, nothing mountable on it, destination outside `roots`, in use as a mount point, or a folder with files in it), `422 passphrase` (needed, or wrong), `500 failed` (the system said no; a volume unlocked by this request is locked again) | The services that serve folders on it are restarted; `restarted` names them
| POST | `/api/drives/unmount` | `{device}` | `{ok, volume, stopped: string[]}` — unmounts, and locks again what Lignite unlocked; also locks a volume that is unlocked and not mounted. When file sharing or the media server has files open on it they are stopped for the unmount and started again; `stopped` names them. `500 failed` while anything else has files open on it |
| POST | `/api/drives/restart-users` | `{device}` | `{ok, restarted: string[], problems: string[]}` — restarts the services that serve folders on a mounted drive (`users` in its `Volume`) |
| POST | `/api/drives/leave` | `{device}` | `{ok, volume}` — stops expecting the drive to be mounted (`remembered.mounted` becomes false), which ends the console's reminder. The folder stays remembered. |
| POST | `/api/drives/arrays` | | `{ok}` — starts software RAID arrays that are not running (`mdadm --assemble --scan`), installing `mdadm` from Debian first if needed |

```ts
type Volume = {
  device: string;            // what to name in mount and unmount: /dev/sdb1, /dev/md127
  name: string;              // its label, or the kernel's name
  size: number;              // bytes
  disks: {name: string; model: string; size: number; transport: string | null; removable: boolean}[];
  encrypted: boolean;
  encryption: string | null; // "LUKS1" | "LUKS2"
  unlocked: boolean;
  raid: string | null;       // "raid1", …; "member" for a drive whose array is not running
  filesystem: string | null; // null while locked
  label: string | null;
  uuid: string | null;
  mountpoint: string | null;
  readOnly: boolean;
  free: number | null;       // bytes, while mounted
  state: "mounted" | "ready" | "locked" | "stopped" | "unsupported" | "blank";
  note: string | null;       // why it cannot be mounted
  remembered: {path: string; readOnly: boolean;
               mounted: boolean} | null;  // mounted: it was mounted when Lignite last had to do with it. Set by mount, cleared by
                                         // unmount and leave. True on a volume that is `locked` or `ready` means a restart or
                                         // unplugging unmounted it, and is what the console's reminder goes by.
  suggested: string;         // a destination to offer when nothing is remembered
};
```

Mounts are made with `systemd-mount` (`nosuid,nodev,noexec`; `umask=0000` on
FAT, exFAT and NTFS) and do not survive a restart.

## Devices

Machines on the local networks, merged by hardware (MAC) address from three
sources: hosts in the configuration that reserve an address, DHCP leases, and
the kernel's neighbour table. The router remembers what it sees, so a machine
that is switched off stays listed.

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/devices` | | `{devices: Device[], settled, vendorList, webPorts, identify, kinds}` — `vendorList`: the IEEE list of network-card vendors is installed; `webPorts`: the ports looked at for web pages |
| POST | `/api/devices/kind` | `{mac, kind}` | `{ok, mac, kind}` — says what a machine is; `kind: null` has the router work it out again |
| POST | `/api/devices/wake` | `{mac, network?}` | `{ok, mac, networks, sent}` — broadcasts a Wake-on-LAN magic packet |
| POST | `/api/devices/scan` | `{network?}` | `{ok, networks, skipped, asked, online}` — asks every address of one network, or of every local network of up to 254 addresses (`skipped` names the larger ones); `429` within 10 s of the last scan |
| POST | `/api/devices/forget` | `{mac}` | `{ok, forgotten}` — a machine still on the network comes back when next seen |
| POST | `/api/devices/ports` | `{mac?}` | `{ok, checked, ports}` — tries the usual web ports on one machine, or on every machine that is online (at most 64), from the router and on the machine's own network; results appear in `/api/devices`; `429` within 10 s of the last look at every machine |

```ts
type Device = {
  mac: string;                 // aa:bb:cc:dd:ee:ff
  name: string | null;         // host name from the configuration, else from DHCP
  address: string | null;
  zone: string | null;         // the network it is on
  online: boolean;             // heard from within the last 90 s and not failing to answer
  lastSeen: number | null;     // Unix seconds; null: never. To the minute while it is online,
                               // so the list does not change, and is not sent again, for that alone
  addressing: 'reserved' | 'dhcp' | 'static';  // static: it set the address itself
  leaseExpires: number | null; // null with 'dhcp': the lease has ended
  remembered: boolean;         // can be forgotten
  vendor: string | null;       // vendor of its network card, from the IEEE list Debian packages;
                               // "Private address" for an address the device invented
  ports: number[] | null;      // web ports found open; null: not looked at since the service started
  portsChecked: number | null; // Unix seconds
  kind: string | null;         // what it is: one of `kinds`; null: nothing to go by
  kindFrom: 'label' | 'announcement' | 'request' | 'name' | 'vendor' | null;
                               // what `kind` rests on, strongest first: the administrator said so,
                               // it announced itself (Bonjour, UPnP), how it asked for its address
                               // (DHCP), a guess from its name, a guess from its vendor
  detail: string | null;       // its model or operating system, when it has said
  label: string | null;        // the kind the administrator chose, if any
  clues: string[];             // what it has said about itself, in words
};
```

`kinds` lists the kinds there are: `phone`, `tablet`, `computer`, `tv`,
`speaker`, `printer`, `console`, `storage`, `camera`, `network`, `iot`,
`other`. `identify` says whether the running configuration has
`devices.identify` on; without it only `label`, `name` and `vendor` can be
what a kind rests on. `POST /api/devices/kind` with `{mac, kind}` sets the
administrator's choice, and with `kind: null` takes it back.

Asking for the list starts a minute of checking on machines that have gone
quiet (an empty UDP datagram to port 33434, which makes the kernel ask by ARP);
`settled` is false for the first seconds of that, while "not online" may still
mean "not asked yet". `mac` is accepted with colons, dashes or no separators.
`wake` without `network` uses the network the machine was last seen on or is
configured for, else every local network; an upstream network is refused.
`sent` is false in demo mode. Nothing is ever sent on an upstream (WAN)
network.

## Plugins

Each plugin has an entry under `Config.plugins`, keyed by its id:
`{enabled, settings}`. Only the plugin understands its settings. What a plugin
is, and how to write one, is in [PLUGINS.md](PLUGINS.md).

| Method | Path | Response |
|---|---|---|
| GET | `/api/plugins` | `{plugins: [...], folder}` — every plugin the router knows about: its manifest, plus `origin` (`shipped` or `local`), `enabled` (in the applied configuration), `problem` (why it cannot be used, or null) and `note` |
| GET | `/api/plugins/status` | `{<id>: <status>}` for each switched-on plugin that reports one; `{error}` in place of a status that could not be had |
| GET | `/api/plugins/{id}/status` | that plugin's status; `409 {error}` when it cannot be asked |
| POST | `/api/plugins/{id}/actions/{name}` | `{ok}` — presses one of the plugin's buttons; the body, if any, is handed to the plugin as the action's arguments. `409 {error}` when it fails, or the plugin is off or has no such action |
| POST | `/api/plugins/resolve` | body `{config}` — what the plugins change about that draft: `{effects, ipv6OffBy, noIpv6By, firewall: [{plugin, text}], failed: [{plugin, why}]}` |

`/api/validate`, `/api/preview` and `/api/apply` ask the plugins too: their
errors and warnings are among the issues, and a switched-on plugin that
cannot be asked is an error.

### Tor

Tor is the plugin `tor`. Its settings are `{scope, networks, routerTraffic,
directNtp}`; `scope: "all"` with `routerTraffic: "tor"` is paranoid mode. Its
status is `{running, bootstrap, summary, circuitEstablished, version, mode,
paranoid, networks}`, and its one action is `new-identity` (fresh circuits for
new connections).

A configuration written before plugins (`version: 1`) kept these settings in a
`tor` section. Reading one moves them to `plugins.tor.settings` and switches
the plugin on if Tor was in use.

`bootstrap` is 0–100 and Tor carries traffic at 100. `mode` is the applied
arrangement: `off`, `networks`, `router`, `paranoid`, or `router-traffic` (only
the router's own traffic). `networks` lists the zones currently behind Tor.

### People

People is the plugin `people`. It has no settings. Its status is `{ready,
problem, people: [{name, state, look?, made}], limits: {passwordMin,
passwordMax}}`: `ready` is false, with the reason in `problem`, while Samba is
not installed; `state` is `ok`, `disabled` or `no-password`; `look` is the
console's word for the person's picture; `made` says the router made the
system account and removes it with the person.

Its actions take a JSON body:

| Action | Body | Effect |
|---|---|---|
| `add` | `{name, password, look?}` | makes the person; the system account too if there is none of that name |
| `password` | `{name, password}` | sets a new password |
| `remove` | `{name}` | takes the person off Samba's list, and removes the system account if the router made it |
| `look` | `{name, look}` | remembers which picture the person has |

A password is 8 to 127 characters without control characters. It is handed to
`smbpasswd` on its standard input and is never stored, logged or returned.
People are not part of `Config`: these actions take effect at once.

## Accounts

| Method | Path | Response |
|---|---|---|
| GET | `/api/system/accounts` | `{accounts: [{name, uid}]}` — accounts a person can log in to over SSH: ordinary ones by name, then root |

An SSH key in `Config.system.sshKeys` names one of these. Applying a key for
an account that does not exist is refused.

## Power

| Method | Path | Body | Response |
|---|---|---|---|
| POST | `/api/system/power` | `{action: "reboot" \| "poweroff"}` | `{ok, action, scheduled}` |

Restarts or powers off the whole machine about a second after responding.
`scheduled` is false in demo mode, where nothing happens. After a reboot the
console should poll `/api/session` until it has failed and then succeeded.

## Software update

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/update` | | `UpdateInfo`; add `?refresh=1` to ask the release location again now |
| POST | `/api/update` | `{version?}` | `{ok, from, to, log, restarting}`; `409 {error}` when nothing was installed |
| POST | `/api/update/rollback` | | same shape; swaps back to the version kept from before the last update |
| GET | `/api/update/progress` | | `{step, seconds}` — the step a running update is on and how long it has been on it; `step` is null when none is running |

```ts
type UpdateInfo = {
  current: string;            // running version, "0.1.2"
  latest: string | null;      // newest release, null when the check failed
  updateAvailable: boolean;
  checkedAt: number;          // unix seconds of the last check (the daemon also checks daily)
  error: string | null;       // why the last check failed
  previous: string | null;    // version kept for rollback
  source: string;             // where releases come from
};
```

`POST /api/update` without a `version` installs the newest release; with one
it installs exactly that release, which may be older. Before the binary is
replaced, the download's SHA-256 must match the release's `SHA256SUMS`, the new
binary must run and report the expected version, and it must accept the
current configuration. When `restarting` is true the daemon restarts about a
second after responding: sessions end, so the console should poll
`/api/session` until `version` equals `to`, then reload.

Each entry of `log` is a finished step followed by the time it took, such as
`downloaded version 0.1.8 from github.com/hinky-dev/lignite (0.9 s)`. The same
lines go to the daemon's log, prefixed `lignite: update:`. `load1`, `load5` and
`load15` in `Status.system` are the load averages; compare them with
`cpuCount`.

## Config

```ts
type Config = {
  version: 2;                                // 1 is still read: its `tor` section becomes plugins.tor
  system: {hostname: string; domain: string; adminPort: number; sshPort: number;
           sshKeys?: Array<{name: string;    // label shown in the console
                            user: string;    // account on the router the key logs in to
                            key: string}>;   // "<type> <key>" from a .pub file, without its comment
           sshPasswordLogin?: boolean;       // false: the SSH server accepts keys only (default true)
           managementInterfaces?: string[]}; // interfaces that are no network here but may reach SSH, the console and ping (e.g. "wlan0")
  networks: Network[];   // each network is also a firewall zone
  hosts: Host[];
  rules: Rule[];         // forwarding policy; first match wins; default is block
  firewall: {flowOffload: boolean; logDrops: boolean};
  dns: {mode: 'recursive'|'forward';
        forwarders: Array<{address: string; tlsName?: string}>;
        intercept: boolean; queryLog: boolean;
        blocking: {enabled: boolean;
                   lists: Array<{name: string; url: string; enabled: boolean}>;
                   allow: string[]; deny: string[]};
        records: Array<{name: string; address: string}>};
  vpn: {wireguard: Array<{name: string; interface: string; address: string;
        listenPort: number; management: boolean;
        peers: Array<{name: string; publicKey: string; allowedIps: string[];
                      endpoint?: string; keepalive?: number}>}>};
  ids: {enabled: boolean; mode: 'ids'|'ips'; networks: string[]; drop: string[]};
  samba: {enabled: boolean; workgroup: string; networks: string[];
          discovery: boolean;              // announce to Finder / Explorer
          shares: Array<{name: string; path: string; comment: string;
                         readOnly: boolean; guest: boolean; users: string[];
                         asOwner?: boolean;      // act as the owner of the share's folder; not with guest or s3
                         s3?: {bucket: string; prefix: string; region: string;
                               endpoint?: string;      // non-AWS services only
                               cacheGb: number; uploadDelaySecs: number}}>};
          // with `s3`, files live in the bucket and `path` is unused
  media: {enabled: boolean;                  // DLNA media server (MiniDLNA), TCP 8200 + SSDP
          name: string;                      // what players show, up to 64 characters
          networks: string[];                // local networks it is offered on, at most 8
          folders: Array<{path: string;      // on the router's disk; not an S3 share
                          kind: 'all'|'audio'|'video'|'pictures'}>};
  portal: {enabled: boolean; networks: string[]; title: string; message: string;
           sessionMinutes: number; passphrase?: string};
  plugins: Record<string,                    // by plugin id; see "Plugins" above
                  {enabled: boolean;         // switched on
                   settings: unknown}>;      // the plugin's own; for `tor`:
                                             //   {scope: 'off'|'networks'|'all',  which networks go through Tor
                                             //    networks: string[],             used when scope is 'networks'
                                             //    routerTraffic: 'direct'|'tor',  the router's own traffic
                                             //    directNtp: boolean}             keep time sync direct
  traffic: {enabled: boolean;                // off by default: keep a history of connections
            networks: string[];              // the local networks recorded; empty: all of them
            days: number;                    // forget what is older (30)
            memoryMb: number};               // the most memory it may take (1024); see "Traffic history"
  devices: {identify: boolean};              // off by default: work out what each machine is from its
                                             // request for an address and its Bonjour and UPnP
                                             // announcements, which the firewall then lets in from
                                             // local networks; see "Devices" in the README
  ipv6: {enabled: boolean;                   // off by default; see "IPv6" in the README
         order?: string[]};                  // local networks first in line for a share of the
                                             // provider's block; the rest follow as listed
  ddns: {enabled: boolean;                   // dynamic DNS through ddclient
         entries: Array<{id: string;         // names the stored password or token
                         provider: 'cloudflare'|'duckdns'|'noip'|'dyndns2';
                         hostnames: string[];
                         zone?: string;      // cloudflare: the domain the names are in
                         login?: string;     // noip, dyndns2: the account name
                         server?: string;    // dyndns2: host or host:port of the update server
                         ipv6: boolean}>};   // publish the IPv6 address too (not noip)
};

type Network = {
  name: string;                // zone name: WAN, LAN, Guest, …
  kind: 'wan'|'lan';
  interface: string;           // physical NIC
  vlan: number|null;           // 802.1Q tag, null = untagged
  address: string|null;        // router address as CIDR; null = DHCP client (WAN)
  gateway: string|null;
  mtu: number|null;
  dhcp: null | {start: string; end: string; leaseHours: number};
  management: boolean;         // console + SSH reachable from this network
  ping: boolean;
  ipv6: boolean;               // takes part when IPv6 is on (default true): an upstream network
                               // asks the provider, a local one hands addresses to its devices
  metric?: number;             // upstream networks only, 1–65535: its place among several; the lowest
                               // carries the traffic while its link is up (left out: the system's own)
  accessPoint?: {              // local networks on a Wi-Fi interface: the Wi-Fi network offered there
    id: string;                //   names the stored passphrase (see /api/wifi/passphrase); never shown
    ssid: string;              //   1–32 bytes
    band: "2.4" | "5";
    channel: number;           //   2.4: 1–13; 5: 36, 40, 44, 48, 149, 153, 157, 161, 165
    width: number;             //   MHz: 20, or on 5 GHz also 40 or 80 (channel 165: 20 only)
    country: string;           //   two letters, e.g. "US"
    security: "wpa2" | "open";
    hidden: boolean;           //   do not announce the name
    isolate: boolean;          //   devices that join cannot reach each other directly
  };
};

type Host = {id: string; name: string; address: string; zone: string;
             mac: string|null;
             position: [number, number, number]};  // no longer used: the console's map places
                                                   // every machine inside its network by itself

type Rule = {
  id: string; name: string;
  source: string; destination: string;      // zone name or 'Any'
  protocol: 'Any'|'TCP'|'UDP'|'ICMP';
  port: string;                             // 'Any', '443' or '8000-8100'
  action: 'Allow'|'Block';
  enabled: boolean;
  sourceHost?: string; destinationHost?: string;       // host ids (for drawing)
  sourceAddress?: string; destinationAddress?: string; // an IPv4 or IPv6 address, or a network in CIDR form; both of one family
  nat?: {publicAddress: string; publicPort: string};   // publicAddress may be 'Any'
  log: boolean;
};
```

Zones available to rules are every `networks[].name` plus every
`vpn.wireguard[].name`.

## Captive portal listener

Separate plain-HTTP listener on port `8480`, reachable only from portal
networks. Not part of the management API: `GET /` shows the splash page,
`POST /accept` opens a session, any other request is redirected to the splash.
