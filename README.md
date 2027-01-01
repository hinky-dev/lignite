# Lignite

A router you build yourself: a minimal Debian 13 install, the packages Debian
already ships for each job, and one Rust program that configures them from a
single document and serves a web console. It also runs on Raspberry Pi OS and
on Arch Linux, on x86-64 and 64-bit ARM (see [Supported systems](#supported-systems)).

Lignite does not implement a firewall, a DNS server or a VPN. It writes the
configuration for the ones the system ships and tells them to reload.

| Need | Provided by (Debian package) | Lignite's part |
|---|---|---|
| Firewall, NAT, port forwards | `nftables` | generates one `inet lignite` table, loaded atomically |
| Interfaces, VLANs | `systemd-networkd` | generates `.network` / `.netdev` units |
| DHCP, local names | `dnsmasq` | generates `/etc/dnsmasq.d/lignite.conf` |
| DNS resolution | `unbound` (recursive + DNSSEC, or DNS-over-TLS forwarding) | generates a drop-in; dnsmasq forwards to it |
| Ad / tracker blocking (Pi-hole style) | `dnsmasq` answers from a block list | downloads lists from their publishers, merges them, keeps statistics |
| VPN | WireGuard (kernel) via `systemd-networkd` | generates tunnels and peers, creates keys |
| IDS / IPS | `suricata`, `suricata-update` | chooses interfaces (IDS) or the netfilter queue (IPS), reads alerts |
| File sharing | `samba` | generates `smb.conf` |
| File shares stored in S3 | `rclone` mount (FUSE) under Samba | generates one mount unit per share, keeps the access keys apart from the configuration |
| IPv6 (optional) | `systemd-networkd`: router advertisements, DHCPv6 prefix delegation | generates the upstream and local network settings and the firewall rules |
| Device list, Wake-on-LAN | the kernel's neighbour table (`iproute2`), `dnsmasq` leases and its `dhcp-script`, the IEEE vendor list (`ieee-data`) | merges and remembers the machines it sees, names their vendors, works out what kind of device each is from what it announces, finds their web pages, sends the wake signal |
| Media server (DLNA) | `minidlna` | generates `minidlna.conf`, opens it on the chosen networks only |
| Dynamic DNS | `ddclient` | generates `ddclient.conf`, keeps the passwords apart from the configuration |
| Attached drives | `lsblk`, `cryptsetup` (LUKS), `mdadm`, `systemd-mount` | lists what is plugged in, unlocks and mounts it, remembers where each drive goes |
| Captive portal | `nftables` set + redirect | serves the splash page, adds clients to the set |
| Routing through Tor | `tor` (transparent proxy) + `nftables` redirects | generates `torrc` and the redirect and no-leak rules |

Target hardware: Dell OptiPlex 5060 SFF (i5-8500, 16 GB) with a dual-port
Intel 10 GbE card. Both supported cards use drivers that are in Debian's
kernel, so no extra packages are needed, and the installer proposes the card's
two ports as WAN and LAN:

| Card | Driver | Notes |
|---|---|---|
| X550-T2 (copper, RJ45) | `ixgbe` | |
| X710-DA2 (SFP+, fiber or DAC) | `i40e` | The card only brings up a link with SFP+ modules it accepts; buy Intel-compatible-coded optics or passive DAC cables. Ports are named like `enp1s0f0np0`. |

Lignite itself does not depend on the card: it works with whatever interface
names the kernel reports.

## Install

On a minimal Debian 13 (no desktop, SSH server only), in a root shell (`su -`;
a minimal install has no `sudo` if you set a root password):

```bash
apt-get install -y curl
```

On Raspberry Pi OS the steps are the same. On Arch Linux, bring the system up
to date first (`pacman -Syu`) and have `curl` installed; the rest is the same.

```bash
curl -fsSL https://github.com/hinky-dev/lignite/releases/latest/download/install.sh -o install.sh
```

```bash
bash install.sh
```

The installer ([install/install.sh](install/install.sh)):

1. works out which system and processor this is, and installs the packages
   above from the system's own repositories (apt on Debian and Raspberry Pi
   OS, pacman on Arch), without letting them start with their stock
   configuration;
2. downloads the `lignite` binary for this processor (x86-64 or 64-bit ARM)
   from the latest
   [GitHub release](https://github.com/hinky-dev/lignite/releases) and checks
   it against the release's `SHA256SUMS`;
3. asks which interface is WAN and which is LAN, writes a starter
   configuration, sets the console password, and starts the daemon.

**It does not change your network.** Until you apply, interfaces, firewall,
DHCP and DNS are untouched. Note that during this window the console listens
on port 8443 of whatever network the machine is on, protected only by its
password; do the install on a trusted network.

Then activate (as root):

```bash
lignite apply
```

Every apply is commit-confirm: press Enter within 90 seconds to keep it. If
you cannot (the change cut off your session), the previous configuration
comes back by itself. For the very first apply, "previous" is the Debian
network setup the installer found.

After that the console is at `https://<LAN address>:8443` (self-signed
certificate), reachable from networks marked for management only.

### Supported systems

| System | Processor | Standing |
|---|---|---|
| Debian 13 | x86-64 | What Lignite is built on and tested on most; the one that has run on real hardware. |
| Debian 13 | 64-bit ARM | Built and unit-tested on ARM in CI. Not yet run on real hardware. |
| Raspberry Pi OS (based on Debian 12 or 13, 64-bit) | 64-bit ARM | Treated as Debian, which it is underneath. Not yet run on a Raspberry Pi. |
| Arch Linux | x86-64, 64-bit ARM | Ported: checked in CI against Arch's own packages and programs. Not yet run as a router. |

Anything else is refused by the installer unless `LIGNITE_FORCE=1` is set, and
then only goes ahead where the system uses apt or pacman.

Each system names things its own way, and Lignite goes by the system it finds
itself on (`lignite platform` prints what it uses). What that changes:

* **Services and accounts.** The file server is `smbd` on Debian and `smb` on
  Arch; the SSH server `ssh` and `sshd`; Tor `tor@default` running as
  `debian-tor`, and `tor` running as `tor`.
* **Arch's dnsmasq and Unbound read one file each**, where Debian's read a
  directory of extra settings. On Arch, Lignite therefore also writes
  `/etc/dnsmasq.conf` and `/etc/unbound/unbound.conf`: two short files that
  point at the directories its settings are in. If you had put settings of
  your own in either, move them into a file of your own in `/etc/dnsmasq.d/`
  or `/etc/unbound/unbound.conf.d/` first.
* **Intrusion detection on Arch needs Suricata installed by you.** Arch's
  repositories have no Suricata package (it is in the AUR). The console lets
  you switch intrusion detection on and says what is missing; applying stops
  with that message until Suricata is there.
* **Announcing shares to Windows** is done by `wsdd2` on Debian and by `wsdd`
  on Arch.
* **Arch's media server cannot read home directories.** Its service is kept
  out of `/home`; keep media on an attached drive or elsewhere.
* **A Raspberry Pi needs the 64-bit Raspberry Pi OS.** There is no 32-bit
  build. Raspberry Pi OS manages the network with NetworkManager; the first
  apply hands the interfaces over to `systemd-networkd`, as it does from
  Debian's `ifupdown`, and a rollback hands them back. A Pi has one wired
  port; its other networks are a USB adapter, VLANs on a managed switch, or
  its Wi-Fi, as an upstream network or as an access point (see below). Do
  not install over the Pi's own Wi-Fi: NetworkManager is what joined that
  network, and the first apply switches it off.

### Setting a machine up over Wi-Fi

Once Lignite's firewall is up, the router's own SSH and console are open only
to the networks that allow management access. An interface that is neither WAN
nor LAN, which is what the Wi-Fi link is on a machine being set up over
Wi-Fi, is closed: a session that is already open carries on, so the apply can
still be confirmed from it, but the next connection is refused.

Lignite can be told to let such an interface in without managing it:

* **The installer asks** about every interface that has an address and will
  be neither WAN nor LAN, and proposes "yes" for the one your SSH session
  comes through (`LIGNITE_MANAGE_FROM="wlan0"` when nobody is there to ask).
* **Later**, under **System → Management access → Also let in from these
  interfaces**, or `system.managementInterfaces` in the configuration. From
  the machine's own keyboard: add `"managementInterfaces": ["wlan0"]` to the
  `system` section of `/etc/lignite/config.json` and run `lignite apply`.

What it opens is SSH, the console and ping, through that interface, and
nothing else: no DNS, no DHCP, nothing is routed for it. Lignite does not
configure the interface and knows nothing about the network behind it, so
every apply says so in a warning. It does not count as a way in when Lignite
checks that a configuration cannot lock you out.

An interface on that list that later becomes one of the networks (Wi-Fi as an
upstream network, say) cannot stay on it: access through a network is that
network's own switch. The console moves it for you: when you add the network,
the interface comes off the list and **Allow this console and SSH from this
network** is ticked. Editing the configuration by hand, do both yourself;
Lignite refuses a configuration that names the interface in both places.

### More than one upstream network, and Wi-Fi as one of them

A router can have several upstream (WAN) networks: a provider's line and a
tethered phone, or a cable and a Wi-Fi network it has joined. Each is a
network of its own, with a **metric** that gives its place among them
(**Networks → edit → Metric**, `metric` in the configuration):

* **The lowest metric carries the traffic** for as long as its link is up.
  When that link goes down its route goes with it and the next one takes
  over; when it comes back, new connections use it again. Left empty, the
  metric is the system's own (1024 for an address asked for by DHCP, 0 for a
  fixed address with a gateway), and two upstream networks with the same
  metric are called out: which one is used is then left to chance.
* **The map shows the order.** With more than one upstream network, each
  one's label on the 3D map carries its place (`1st`, `2nd`, …) and its
  metric, and says which one is carrying the traffic right now, which is
  standing by, and which has no route at the moment. The Networks table says
  the same.
* **A rule names one network.** What is allowed out through one upstream
  network says nothing about another, so a new one carries nothing until
  rules name it. Adding an upstream network offers to copy the rules that
  let traffic out through the existing one, and the configuration check
  warns while an upstream network has none.
* **A Wi-Fi interface can be an upstream network**, joined to someone else's
  Wi-Fi (or an access point of the router's own; see the next section).
  Lignite gives the interface its address and its metric. Joining the Wi-Fi
  network, its name and passphrase, stays with the program that does it on
  the router, `iwd` or `wpa_supplicant`; Lignite keeps no passphrases of
  networks it joins. The configuration check says so when nothing
  is joining a network on that interface, when `iwd` is set to hand out the
  address itself (two programs would then ask for one), and when
  NetworkManager is the one running, because Lignite switches that off.
* **What it does not do yet.** The switch is by link: Lignite does not test
  whether the internet can be reached through a link that is up, so a
  provider that stops answering is not noticed. The second upstream network
  is for going out, not for being reached: an answer to something that came
  in through it leaves by the preferred one. No load is shared between them.

With several upstream networks, start-up waits until any one of them is
online, not all, and the kernel's check of where a packet came from is
loosened on the upstream ports only.

`tests/sandbox/ipv6.sh` sends real packets through a router with two upstream
networks: the one with the lower metric carries them behind its own address,
nothing leaves through the other until a rule names it, it takes over when
the first one's route goes, and the first gets new connections back when it
returns.

### A Wi-Fi access point

A local network on a Wi-Fi interface is a Wi-Fi network of the router's own:
devices join it and are on that network, with its DHCP, its DNS and its
firewall rules like any other local network's. **Networks → Add network**,
choose the Wi-Fi interface, and the access point's settings appear:

* **Wi-Fi name and passphrase.** The passphrase (8 to 63 characters) is sent
  to the router once and stored there in a file only root can read. It is
  not part of the configuration, its exports or its previews, and no request
  returns it; the console only knows whether one is stored. From the
  router's own keyboard: `lignite wifi passphrase NETWORK`. Changing it
  restarts the access point, and devices have to be given the new one.
  An access point with no passphrase stored is not started. *Open, no
  passphrase* is there for a guest network behind the guest portal.
* **Country, band, channel and width.** The country (two letters, such as
  `US`) decides which channels the radio may use. 5 GHz is faster and
  reaches less far than 2.4 GHz. On 5 GHz the channels offered are the ones
  that need no radar detection (36 to 48, 149 to 165), 20, 40 or 80 MHz
  wide; on 2.4 GHz channels 1 to 13, 20 MHz wide. If an access point does
  not start on 80 MHz with a particular radio, try 20.
* **Keep devices apart**, so that those that join cannot reach each other
  directly, and **do not announce the name**.

`hostapd`, the system's own access-point program, runs it; Lignite installs
it at the first apply that needs it, writes its settings under
`/etc/lignite/hostapd`, and runs it under a service of its own for each
radio (`lignite-ap@wlan1.service`). That service starts when its interface
appears and stops when it goes, so a USB adapter can be unplugged and
plugged back in. **System → Services** lists each access point and can
restart it; the Networks table and `lignite wifi` say whether it is on the
air and how many devices have joined.

The configuration check asks the radio what it can do (with `iw`): a driver
that cannot run an access point, or a band the radio does not have, is an
error before anything is applied.

**Installing onto a machine whose local network is Wi-Fi** (a Raspberry Pi
with its one cable to the network it sits behind): name the Wi-Fi interface
as the LAN, and the installer asks for the Wi-Fi name, the country and the
passphrase, and stores the passphrase apart from the configuration. If you
are connected through what will be the WAN side, it also asks whether SSH
and the console should stay reachable from there, and proposes yes; without
that, the only way in afterwards is the new Wi-Fi network. Say yes when that
side is your own network, not when it is the internet. From a shell the same
is `lignite init --wan eth0 --lan wlan0 --wifi-name NAME --wifi-country US
--wan-management`.

The WAN side asks for its address again when Lignite takes the interface
over, and may be given a different one than it had: the session you applied
from then hangs. Apply with a longer wait (`lignite apply --confirm 600`),
look the new address up on the router that handed it out, and confirm there
(`lignite confirm`, or in the console). If you do not, the previous setup
comes back.

What it does not do yet: WPA3, the radar-detection channels, several Wi-Fi
names on one radio, and bridging (an access point is a network of its own,
not an extension of a cabled one; a firewall rule lets the two talk). One
radio is either an upstream network or an access point, not both. `iwd`
takes every Wi-Fi interface for itself unless it is started with
`--nointerfaces wlan1`; where `iwd` joins the upstream Wi-Fi network, keep
it off the access point's radio, and the check reminds you.

### Non-interactive install

```bash
LIGNITE_WAN=enp1s0f0 LIGNITE_LAN=enp1s0f1 LIGNITE_LAN_ADDR=192.168.10.1/24 LIGNITE_PASSWORD='…' bash install.sh
```

For a Wi-Fi LAN: `LIGNITE_WIFI_NAME`, `LIGNITE_WIFI_COUNTRY` (two letters) and
`LIGNITE_WIFI_PASSPHRASE`. `LIGNITE_WAN_MANAGEMENT=1` keeps SSH and the
console reachable from the WAN side, and `LIGNITE_MANAGE_FROM="wlan0"` from
an interface that is neither.

Other settings: `LIGNITE_VERSION=v0.1.0` installs a specific release,
`LIGNITE_BINARY=/path/to/lignite` installs a binary you copied over yourself,
and `LIGNITE_BASE_URL` downloads from another HTTPS location such as a
CloudFront distribution. Should the repository ever be private again, set
`LIGNITE_GITHUB_TOKEN` to a token with read access and the installer
downloads through GitHub's API instead.

## File shares stored in S3

A share can keep its files in an S3 bucket instead of on the router's disk.
Devices see an ordinary network folder; the router mounts the bucket with
`rclone`, buffers files on their way in and out, and uploads a saved file a few
seconds after it is closed.

Set it up under **File sharing → Add share → Stored in: An S3 bucket**, or in
the configuration plus:

```bash
lignite s3-key set <share>
```

* **The access key is not in the configuration.** It is stored in
  `/etc/lignite/secrets`, readable by root only, and is left out of exports,
  saved generations and previews. The console can replace or remove it, never
  show it.
* **Give the key only what it needs.** The share editor shows an IAM policy
  limited to the one bucket (or folder in it). Create an IAM user for the
  share with that policy; do not use your account's main key.
* **If the bucket is not connected, the share refuses connections**, so files
  are never saved onto the router by mistake.
* Other S3-compatible services work by entering their endpoint.

What it is not: a real file system. Renaming is a copy and a delete, changing a
large file uploads all of it again, and if two devices edit the same file the
last save wins. A file is only on the router until its upload finishes; the
File sharing page shows how many are still waiting. Speed is your internet
upload speed, and S3 charges for storage, for every request and for downloads.

**Show up in network browsers** (off by default) announces the file server over
mDNS and WS-Discovery on the networks that may use it, so it appears in Finder
and Windows Explorer.

`tests/sandbox/s3.sh` mounts a bucket with the real `rclone` against a local
S3 stand-in and uses it like a network folder; it runs on every push and before
every release.

## Plugins

Some of what Lignite does comes as plugins: one capability each, switched on
under **System → Plugins**. A plugin that is on has its own page in the left
navigation, in the place it names; one that is off takes no room there and
runs nothing. Like every other change, switching one on or off is part of your
draft and takes effect when you apply it.

* **Three ship with Lignite:** Tor, Operating system and People (all below). A router that
  was already using Tor keeps using it after an update: the plugin is switched
  on for it.
* **Anyone can write one.** A plugin is a folder under
  `/usr/local/lib/lignite/plugins/` holding a manifest and one compiled native
  program; scripts are refused. No rebuild of Lignite is needed.
  [docs/PLUGINS.md](docs/PLUGINS.md) describes the contract, and
  [an example](crates/lignite/examples/plugin_hello.rs) is in the repository.
* **A plugin is trusted as much as Lignite itself.** Its program runs as root
  and nothing checks who wrote it. Only install plugins whose author you trust.
* **A plugin never edits the firewall.** It asks for what it needs, such as a
  port opened to a network, and Lignite writes the rules. What each plugin
  asked for is listed on the Firewall page.
* **A plugin that cannot be used stops the apply.** If one that is switched on
  is missing, crashes or answers nonsense, nothing is applied until it is fixed
  or switched off.

From the command line: `lignite plugins` lists them, `lignite plugins enable
ID` and `lignite plugins disable ID` change the stored configuration, and
`lignite apply` puts that into effect.

## People

**People** is a plugin that ships with Lignite: switch it on under System →
Plugins and a **People** page appears under File sharing. It makes the
accounts that sign in to the router's file shares, so nobody has to open a
terminal on the router for it.

* **Add a person** with a name and a password. Change a password or remove a
  person from their card. All three happen at once, on the router: people are
  not part of the draft, because a configuration never holds a password.
* **Where a password goes.** From the console to the router over the console's
  encrypted connection, then straight to Samba on the standard input of
  `smbpasswd`. Samba keeps a scrambled form of it. Lignite keeps it nowhere:
  not in the configuration, not in an export, not in a file or a log of its own.
* **Each person has a picture**, drawn in the browser from their name by
  [DiceBear](https://www.dicebear.com) in one of eight styles, all in the
  public domain. Nothing is uploaded: the router remembers only the name of the
  style. The pictures also show on the File sharing page, where a share's
  editor offers the people to tick.
* **What is made on the router.** Samba needs a system account of the same
  name. If there is none, Lignite makes one that cannot log in to anything
  and has no home folder, and removes it again when the person is removed.
  An account that was already there is given access to the shares and is left
  in place afterwards. Accounts the system itself uses cannot be made people.
* **Which shares a person may open** is still set on each share. A share whose
  list of accounts is empty is open to every person, so take care when
  removing the last name from one.
* It needs Samba, which the router installs when File sharing is first applied.

The same from the command line, for a router without the plugin:
`lignite smb-user list`, `add NAME`, `password NAME` and `remove NAME`.

## Operating system

The **Operating system** plugin (System → Plugins; its page then sits in the
navigation after System) shows what the router runs on and keeps the system's
packages up to date.

* **What it recognises.** Debian, Raspberry Pi OS and Arch Linux, on x86-64
  and on ARM (64-bit and 32-bit), with the kernel and, where the machine says,
  the hardware: a Raspberry Pi's model, or a PC's vendor and product. Anything
  else is shown as it describes itself. The page says how far Lignite has
  been tested on the system it finds; see [Supported systems](#supported-systems).
* **Check for updates** looks, and installs nothing. On Debian and Raspberry
  Pi OS it refreshes the package lists and asks apt what an upgrade would
  bring. On Arch it works on its own copy of the package lists, because
  refreshing the system's own without upgrading would leave the next install
  half-updated.
* **Install updates** brings every package to its newest version: `apt-get
  upgrade --with-new-pkgs`, or `pacman -Syu`. Configuration files that Lignite
  or you changed are kept as they are. The work runs as a unit of its own
  (`lignite-os-packages`), so it carries on if you close the page, if Lignite
  restarts, or if Lignite itself is among what gets updated. The page follows
  along and shows what the package manager said
  (`/var/log/lignite/os-packages.log`).
* **Restart needed.** The page says when a restart would finish an update:
  the system flags it, the running kernel has been replaced, or a newer
  kernel was installed since the router started. Restarting stays your call,
  from System.

From a shell: `lignite os` shows the same, `lignite os check` looks for
updates and `lignite os upgrade` installs them, both in the foreground.
Plugins are told which system and architecture they run on (`facts.os`,
`facts.arch`), so one can use the right package or service name for each.

## Tor

**Tor** is a plugin that ships with Lignite: switch it on under System →
Plugins and its page appears in the navigation. It sends traffic through the
Tor network. Tor itself is Debian's `tor` package, installed the first time a
configuration asks for it.

| Option | Networks behind Tor | Router's own traffic |
|---|---|---|
| Selected networks | the ones you pick | your choice |
| Whole router | every local network and VPN tunnel | your choice |
| **Paranoid** | every local network and VPN tunnel | through Tor |

The router's own traffic (updates, blocklist and detection-rule downloads) can
be set to direct or Tor in any of them; Paranoid is simply whole router with
that set to Tor, so nothing reaches the internet any other way.

On a network behind Tor:

* TCP connections and name lookups go through Tor. `.onion` addresses work.
* Everything else bound for the internet (UDP: calls, most games, WireGuard)
  is refused, not sent directly. If Tor is down there is no internet; traffic
  never falls back to the normal connection.
* The router's other local networks stay reachable, subject to the firewall
  rules, and are never sent through Tor.
* Ad and tracker blocking still applies in Whole router and Paranoid modes.
  With Selected networks, those networks' lookups go straight to Tor.

With the router's own traffic set to Tor, only Tor's own account may open
connections to the internet. Time synchronisation is the one exception, on by
default: it is UDP, which Tor cannot carry, and Tor fails once the clock drifts.

This hides your address from the sites you visit and your destinations from
your provider. It is not anonymity by itself: devices and browsers still
identify themselves through logins and cookies. Use Tor Browser for that.

`tests/sandbox/tor.sh` checks all of this against the generated firewall in a
network of namespaces with a stand-in Tor and a stand-in internet; it runs on
every push and before every release.

## IPv6

Off by default; **Networks → IPv6** switches it on. The router then asks the
provider for an address and for a block of addresses to hand on (router
advertisements and DHCPv6 prefix delegation, by `systemd-networkd`), gives
each local network that takes part a /64 of that block with itself at `::1`,
and announces it there, so devices configure themselves and use the router
for DNS.

There is no address translation with IPv6: every device gets a public
address, and the firewall is all that stands in front of it. So:

* **Nothing from the internet can open a connection inwards** unless a rule
  from the upstream network allows it, exactly as the rules already read.
  Such a rule now reaches real devices, and the configuration check says so.
* **Networks behind Tor or the guest portal get no IPv6**, and the router's
  services are closed to IPv6 there: both are policed by IPv4 address, and
  IPv6 would be a way around them. Routing everything through Tor turns IPv6
  off altogether.
* **A network can opt out** (edit the network), and a network that does not
  take part routes no IPv6 at all, whatever a device there configures.
* **A rule that blocks one device by its IPv4 address** does not stop that
  device's IPv6 traffic. The check warns about each such rule.

Each local network needs its own block from the provider. The router asks for
room for sixteen; a provider that delegates a single /64 gives IPv6 to one
network only. Which one is yours to choose: the IPv6 table shows each
network's place in line, and **Make first** puts a network at the front
(`ipv6.order` in the configuration; networks not named there follow in the
order they are listed).

When a network's share changes (the order is changed, the network is opted
out, or IPv6 is switched off), Lignite removes the address and the route it
had there before the networks are reconfigured. `systemd-networkd` leaves both until they expire,
and a router with two routes for one block sends half of the answers out of
the wrong port.

`tests/sandbox/ipv6.sh` loads the generated ruleset into a real kernel inside
a namespace and sends packets through it: a device reaching out and getting
its answers, the internet failing to reach in, the networks that take no part,
the router's own exposure, and IPv4 unchanged. It runs on every push and before
every release.

## Devices and Wake-on-LAN

**Networks → Devices** lists every machine on the local networks, not only the
ones that took an address from DHCP. Three sources are merged by hardware
(MAC) address:

* hosts in the configuration that reserve an address,
* current DHCP leases,
* the kernel's neighbour table: every machine that has exchanged traffic with
  the router, whichever way it got its address.

What the router sees it remembers (`/var/lib/lignite/devices.json`, for 90
days after the last sign of life), so a machine that is switched off stays in
the list with its **Wake-on-LAN** link. While the list is open the router
quietly asks the machines that have gone silent whether they are still there,
so "online" is current; **Scan** asks every address of every local network (of
up to 254 addresses each) to find machines that are on but have never talked
to the router. Column headings sort the list, by network for example.

**Wake-on-LAN**, on every row, broadcasts a magic packet on that machine's own
network, never upstream. A machine the router has never seen gets a row once
it is added as a host with its MAC address (Firewall page), or can be woken by
MAC address from a shell:

```bash
lignite devices [--scan [NETWORK]]
```

```bash
lignite wake NAME-OR-ADDRESS-OR-MAC [--network NETWORK]
```

Wake-on-LAN has to be switched on in the machine itself (firmware setup, and
on Linux usually `ethtool -s <port> wol g`), and it reaches machines connected
by cable to the same network as the router: not Wi-Fi clients, and not
machines behind another router. Nothing confirms that a wake signal arrived;
the machine showing up as online is the confirmation.

**Vendor.** Under each name the list shows the vendor of the machine's
network card, looked up from the first half of its hardware address in the
IEEE's list as Debian packages it (`ieee-data`; installed with Lignite, or
fetched quietly at the next apply on a router installed before this). Phones
and laptops that invent an address for each network have no vendor to show and
are listed as "Private address".

**What each device is.** The list gives every device a kind (phone,
computer, printer, television, speaker, and so on), which also decides its
shape on the network map, and says what the kind rests on. You can always
choose the kind yourself; that is kept (`/var/lib/lignite/devices.json`) and
outranks everything else. Left alone, the router goes by the device's name
and the vendor of its network card, and calls both a guess.

With **Tell devices apart by what they say** switched on (Networks → Devices;
off by default), it goes by what devices say about themselves instead:

* **Their request for an address.** The DHCP server passes on the vendor
  class a device gives (`android-dhcp-14`, `MSFT 5.0`) and the list of options
  it asks for, which differs by operating system. This reaches Lignite through
  dnsmasq's `dhcp-script`, on each new lease and each renewal.
* **What they announce.** Bonjour (mDNS) and UPnP (SSDP) announcements often
  name the kind and the model outright: a printer announces printing, a
  Chromecast its model. The router listens for both on the local networks, and
  the firewall lets them in from there: Bonjour sent to its group address, and
  UDP port 1900. A UPnP announcement points to a description page on the
  device; the router fetches that one page, from the device that advertised it
  and nowhere else, at most once a day.

Nothing is probed: no port is tried that a device did not advertise. When
you press **Scan**, and once when listening starts, the router also asks by
Bonjour and UPnP what is out there, one question each per local network.
Announcements from upstream, or from an address that is not on a local
network, are ignored. Hover over a device's kind to see what the router heard
from it.

**Find web pages** has the router try the ports a device's own web page
usually lives on (80, 443, 8080, 8443, 8081, 8000, 8888, 5000, 5001, 9090) on
every machine that is online, and links to the ones that answer; `lignite
devices --web` does the same in a shell. A link opens in a new tab and goes
from your browser straight to the device, so it works from a network your
firewall rules allow to reach that device. The router only looks when asked,
only on the machine's own network, and only at those ports.

`tests/sandbox/devices.sh` builds a small network inside a namespace, with the
far end of each port held by the test, and checks on the wire that the magic
packet is correct, that a scan finds machines with fixed addresses, that a
machine which stops answering stays listed, that exactly the usual web ports
are tried and the open ones reported, and that nothing leaves on the upstream
port; it runs on every push and before every release.

## Traffic history

**Traffic** keeps a history of the connections that pass through the router
and answers questions about it: which machines talked to which countries,
sites and companies, when, and how much. Pick a span (an hour, a day, a week,
a month); click a country, a site, a company or a machine to see only that;
type part of a site's name to search. Below the lists is every single
connection, newest first, with the machine, the name it asked for, the
address, what the port is usually for, the bytes each way and how long it
lasted. Connections still open are shown as open.

It is off by default, because it is a record of what everyone on the network
does online. Switch it on for all local networks or only some, say how many
days to keep (30) and how much memory it may use (1 GB holds about ten
million connections; when it is full the oldest make room). It stays on the
router: nothing is sent anywhere.

No packet is copied or opened. The pieces come from what the router already
does:

* **Connections** from the firewall's own tracking (`conntrack`), with byte
  counts. A connection is recorded when the kernel lets go of it, up to two
  minutes after its last packet, so "lasted" runs a little long.
* **Names** from the router's DNS server: its log says which machine asked
  for which name and which addresses it was given, so a connection gets the
  name its machine had in mind, not a guess from the address. The DNS query
  log has to be on (it is by default).
* **Machines** by hardware address, so a machine keeps its history when its
  address changes. The names shown are the ones on the Devices list.
  A machine that comes in over a WireGuard tunnel has no hardware address
  there and is listed by its tunnel address.
* **Countries and companies** from tables of address ranges that the router
  downloads once a month from [DB-IP](https://db-ip.com) (their free "Lite"
  tables, Creative Commons Attribution 4.0). Lookups happen on the router.

What it cannot tell you:

* **What was said.** Nearly everything is encrypted; only who, where, when
  and how much is visible. Not the pages, not the addresses within a site.
* **The name, sometimes.** A machine that looks names up somewhere else (its
  own encrypted DNS) or is given an address directly shows by address only.
  The page counts these.
* **Where a server really is.** The country is where an address is
  registered. A large network may register addresses in one country and use
  them in another, and a site behind a delivery network shows as that
  network's nearest machines. The company is often the better clue.
* **What a machine's own VPN carries.** Only the VPN's server shows. Networks
  sent through Tor show the destination the machine asked for, not how it
  got there.

The history is held in memory and written to `/var/lib/lignite/traffic`, one
file of connections and one of names a day, readable by root only; a restart
loses at most a few seconds. **Forget the history** deletes all of it. From a
shell, `lignite traffic` prints the busiest machines, countries, sites and
companies of the last day (`--hours N`, `--device X`, `--json`), and
`sudo lignite traffic --tables` downloads the tables now.

`tests/sandbox/traffic.sh` checks this against the kernel's own connection
tracking, with real address translation between a machine and a server: that
a connection out and one let in are recorded from the local machine's side
with name, country, company and bytes, that what goes to the router itself is
left out, that the history survives on disk and is gone when cleared, and
that switching it off stops it. It runs on every push and before every
release.

## Media server

**File sharing → Media server** runs MiniDLNA (Debian's `minidlna` package,
installed the first time it is switched on). Televisions, consoles and players
on the networks you choose find it by themselves and play the films, music and
pictures in its folders.

* It listens on, announces itself on, and is allowed by the firewall from the
  chosen networks only (TCP 8200, and UDP 1900 for discovery). Never upstream.
* There are no accounts. Anyone on those networks can play everything in the
  folders; nobody can change anything through it.
* Each folder is looked in for everything, or only for music, video or
  pictures. The folder of a file share works well: copy files in over the
  network and they appear on players shortly after. **Rescan folders** goes
  through everything again.
* Folders have to be on the router's disk and readable by the account
  `minidlna`; the console says when one is missing or unreadable. A share
  kept in S3 cannot be served: the server would download every file to read
  what it is.

`tests/sandbox/media.sh` runs the real MiniDLNA with the generated settings
behind the generated firewall, plays a television asking who is there, and
checks that it is answered on the local network and that neither the server
nor its announcements can be reached or heard upstream.

## Attached drives

**Drives** lists every drive plugged into the router, apart from the one it
runs from: what it is, whether it is encrypted, which filesystem is on it,
and where it is mounted. A drive appears as it is plugged in: the kernel
reports it, and the router tells the open page.

* **Mount** asks for a folder under `/mnt`, `/media` or `/srv`, creates it if
  needed, and remembers it for that drive. The next time, the folder is
  already filled in. A folder that has files in it is refused, because
  mounting over them would hide them.
* **Encrypted drives** (LUKS1 and LUKS2, made with `cryptsetup`) ask for
  their passphrase every time. It is handed to `cryptsetup` on its standard
  input and kept nowhere: not in the configuration, not in what is
  remembered, not in a log. Unmounting locks the drive again.
* **RAID.** A hardware RAID enclosure appears as one drive. Two drives that
  form a Linux software RAID array (`mdadm`) appear as one array, encrypted
  or not; if the array is not running, **Start array** starts it (installing
  `mdadm` from Debian the first time).
* **Filesystems:** ext2/3/4, XFS, Btrfs, F2FS, FAT, exFAT and NTFS. Anything
  else is named and left alone. Lignite never formats, repairs or changes a
  drive.
* Drives are mounted `nosuid,nodev,noexec`: nothing on one can run as a
  program on the router. FAT, exFAT and NTFS keep no permissions, so every
  account on the router may read and write them; who reaches them over the
  network is decided by the file share.
* To use a drive from other machines, point a file share or a media folder
  at its folder.
* **Nothing is mounted again by itself.** After a restart or after
  unplugging, a drive stays unmounted until you mount it: mounting an
  encrypted drive without you would mean the router keeping its passphrase.
  The console says so on every page while such a drive is attached, names the
  file shares and media folders that have nothing to serve meanwhile, and
  offers to mount it there and then. **Leave it unmounted** stops the
  reminder; a drive you unmounted yourself is never reminded about. Until it
  is mounted its folder is empty and belongs to root, so shares pointed into
  it show nothing and take no files.
* Unmount before unplugging. If file sharing or the media server has files
  open on the drive, Lignite stops them for the moment of the unmount and
  starts them again, and says so. Unmounting is still refused while anything
  else on the router has files open on it. A drive pulled out while mounted
  is unmounted by the system.
* What serves folders on a drive starts afresh with it: mounting restarts
  file sharing or the media server if a share or media folder is on the
  drive, so that they see the drive and not the empty folder that was there
  before. Beside a mounted drive the page names those services, with a
  button to restart them by hand, for a drive that was moved to another
  socket or a share that looks empty.

```
lignite drives                         list them
sudo lignite drives mount /dev/sdb1 /mnt/archive
sudo lignite drives mount /dev/sdb1    where it went last time
sudo lignite drives unmount /dev/sdb1
sudo lignite drives leave /dev/sdb1    stop the reminder that it is not mounted
sudo lignite drives start-arrays
```

The mounting is done with `systemd-mount`, not `mount`: the Lignite service
has its own view of the file system, and a mount made inside it would be
invisible to Samba and everything else.

`tests/sandbox/drives.sh` makes drives out of files (plain, LUKS2, FAT,
blank, and two in an encrypted RAID 1 array) and has Lignite list, unlock,
mount and unmount them for real, some of it from inside a service confined
like the Lignite service. It checks what is refused, that a mount made from
the confined service is there for the rest of the machine, that nothing on a
drive can run, that a drive in use is not unmounted, that one held by the file
sharing service is let go by stopping that service for a moment, and that
the passphrase is written nowhere.

## Dynamic DNS

**DNS & blocking → Dynamic DNS** keeps a name pointed at the router as your
provider changes its address, so the router can be found from outside: for a
WireGuard tunnel home, say. Debian's `ddclient` does the updating (installed
the first time this is switched on); Lignite writes its settings.

* Services: Cloudflare (an API token for one domain), DuckDNS, No-IP, and any
  service that takes "dyndns2" updates.
* The address published is the one on the upstream port, read from the port
  itself. No outside service is asked what it is. If the router sits behind
  another router, that address is a private one and publishing it is no use.
* The password or token is sent to the router once and stored there, readable
  by root only (`/etc/lignite/secrets/ddns`). It is never shown again and is
  not part of the configuration, its previews or its exports. `ddclient`'s
  own settings file, which has to contain it, is readable by root only too.
  It may not contain a space, a quote (`'`) or a backslash; use the token or
  update key the service offers instead of an account password.
* The updater looks at the address every five minutes and contacts the
  service only when it has changed. The page shows what was last published
  for each name, and why if the service refused.
* A name says where the router is and nothing more. What can be reached there
  is still decided by the firewall rules.

```bash
lignite ddns status
```

```bash
sudo lignite ddns secret NAME
```

`tests/sandbox/ddns.sh` runs the real `ddclient` with the generated settings
against a stand-in service over TLS and checks what it sends, that an
unchanged address is not sent again, and that a changed one is.

## SSH keys

**System → SSH keys** takes a public key pasted from a `.pub` file, the account
on the router it logs in to, and a name. After you apply, that key logs in
over SSH from any network that allows management access:

```bash
ssh account@router-address
```

The keys are part of the configuration (`system.sshKeys`), so they are
reviewed, applied, rolled back and exported like everything else. Public keys
are not secret.

* **Nothing pasted is copied through.** A line of `authorized_keys` can carry
  options that run a command or forward ports for whoever logs in with it.
  Lignite takes the pasted line apart, checks that the key is what its type
  says, and writes it back out from the parts: key type, key, and a label of
  harmless characters. Anything in front of the key type, a second line, or a
  private key pasted by mistake is refused; the console clears a private key
  from the field and sends it nowhere.
* **Where they are kept:** one file per account under
  `/etc/ssh/lignite-authorized-keys/`, which only root can change, and a
  single setting in `/etc/ssh/sshd_config.d/10-lignite.conf` that has the SSH
  server read it as well as the usual `~/.ssh/authorized_keys`. With no keys
  configured, neither exists and the SSH server is not touched.
* **The SSH server is reloaded, never restarted,** and only when that setting
  appears or goes away; a configuration it rejects is not loaded. Removing a
  key takes effect at the next login.
* **The account must already exist;** Lignite does not create accounts.
* **Password logins over SSH** stay as they are unless you turn them off with
  the switch on the same card (`system.sshPasswordLogin: false`). Off, the
  SSH server accepts keys only: Lignite adds `PasswordAuthentication no` and
  `KbdInteractiveAuthentication no`, then asks the server what is really in
  effect and warns if another file under `/etc/ssh` keeps passwords on. The
  console has its own password and is not affected, and neither is a keyboard
  and screen on the router, so the switch can always be turned back. Turning
  it off with no key listed is allowed, with a warning.

`tests/sandbox/ssh.sh` starts a real OpenSSH server that reads keys only from
what Lignite generated and logs in to it with real keys: the keys that were
added work, one that was not does not, a line carrying a command is refused
and never reaches a file, a removed key stops working at the next login, and
with passwords switched off the server stops offering them while keys still
log in.
It runs on every push and before every release.

## A rule from anything you see

Wherever the console shows an address or a site's name, a small shield button
beside it makes a rule about it: on the Traffic page (each connection, and the
Sites and Machines lists), the intrusion alerts, the DNS query log and its top
lists, the device list on Networks and the guest portal's sessions.

* **For an address** it offers a firewall rule: block or allow, connections to
  it or from it, and who is on the other side. That starts as the machine the
  address was seen talking to, and can be widened to its network or to every
  network. Where the place knows what the connection was for, the rule can be
  kept to that one port.
* **It goes where it works.** Rules are read from the top and the first match
  decides, so a new block is put in front of the rule that would have let the
  connection through, and the dialog says which rule that is. If an existing
  rule already does all of it, it says so and adds nothing.
* **For a name** it offers the DNS lists instead: always block (with every name
  under it) or always allow, which is the way out for a name a block list
  refuses by mistake. That is not a firewall rule and applies to every machine
  that asks the router for names. A connection that has both an address and a
  name offers both.
* **Nothing changes until you apply.** The rule or the name is added to your
  draft. "Add and fine-tune" opens it in the rule editor on the Firewall page.
* **IPv6.** A rule can name an IPv6 address or network as well as an IPv4 one
  (the rule editor has a field for it). A rule about an IPv6 address cannot
  name one local machine, because the router knows machines by their IPv4
  addresses; it covers the machine's network.
* Connections that are open when a block is applied carry on until they end.

## Console extras

* **Adding a network offers its internet rule.** A new local network can reach
  nothing until a firewall rule allows it. When one is added, the console asks
  whether to put a rule letting it reach the internet into the draft.
* **Intrusion detection → Alerts** has a Network column: the local network
  either end of the alert belongs to (by IPv4 range, or by the IPv6 block the
  network holds at that moment), "A → B" between two of them, and otherwise
  the network Suricata saw the packet on.
* **The network map** is the same 3D view on **Overview**, **Firewall** and
  **Networks**, and it only draws what exists. An area is a network or a VPN
  tunnel. A shape is a machine: the router in the middle, and inside each
  area the devices the router has seen there (solid while online, a faint
  outline once they have gone), the hosts named in the configuration, and a
  tunnel's peers. A line is a firewall rule, green for allow and red for
  block, from a device or a network's border to another. Selecting a network
  or a device picks out the rules about it; on **Firewall**, *Connect to*
  draws a new rule from it, and a device the router found by itself is saved
  as a host when a rule first names it.
* **Networks → Hardware interfaces** lists every network port the machine
  has, including ones no network uses yet (a newly installed card shows up
  here), with driver, MAC, link state and which networks use it.
* **Receive buffers.** Lignite sets the receive ring of its network ports to
  4096 packets where the card allows it (a systemd `.link` drop-in for boot,
  and `ethtool` during activation, which restarts a port once for a second or
  two). Card defaults of a few hundred overflow when a burst arrives while
  the processor is in a deep idle state, which shows as `rx_missed_errors`
  in `ip -s link`.
* **Starting without the provider.** When the system starts, anything that
  asks for the network to be online waits for the upstream port, and only
  for that one. Lignite limits that wait to 30 seconds (a drop-in for
  `systemd-networkd-wait-online.service`; systemd's own limit is two
  minutes), so with the cable out or the provider down the local networks
  still get their resolver and their shares promptly. This matters most on
  Arch Linux, whose Unbound waits for the network to be online.
* **System → Power** restarts or powers off the router.
* **System → Services** lists the services Lignite runs on this router and
  has in use (the firewall, DNS and DHCP, the resolver, file sharing, the
  media server, intrusion detection, plugins' services and so on), each with
  whether it is running and for how long, and a button to restart it. A
  service that has failed or stopped is named at the top. Where a restart
  interrupts something (names stop resolving for a second, open files on
  shares are closed) the console says what and asks first. The firewall is
  reloaded, not restarted: its rules are loaded again in one step and
  connections carry on. Only the services on the list can be restarted.
  From a shell: `lignite services`, and `sudo lignite services --restart
  smbd`.
* **Light, dark or the system's choice.** The switch at the top right pins
  the console to a light or a dark theme, or lets it follow the system, which
  is the default; the choice is kept in the browser.
* **System → Ports** shows the router's own case in 3D with its sockets on
  it: USB, network and video. A socket with something in it has a plug
  standing out of it; a blue insert marks USB 3 and a white one USB 2.0.
  Click a socket for what is plugged in, the speed it is running at and the
  speed the socket can do. A drive or network adapter held to USB 2.0 speed
  in a slow socket is pointed out, with how many faster sockets are free.
  The picture follows what is plugged in and pulled out as it happens. Where
  a socket is on the case is rarely known (firmware often does not say, or
  says the same of every socket), so sockets wait on a shelf in front of the
  case until you say which face each is on; plug something in to see which
  one it is. The case is a plain box for now. From a shell: `lignite ports`,
  or `lignite ports --json`.
* **Three colour schemes**, chosen under **System → Appearance** and kept in
  the browser as well. *Ember* is wine, cream, sand and two browns, after the
  coal the router is named for; *Glacier* is a teal on pale greys with a
  blue-black for the dark; *Beacon* is a sky blue over three navies, with
  reds. A scheme sets the console's own colour, the tint of every surface,
  the blend the mark and the name are drawn in, and the colours of the
  networks on the map, which stays dark in either theme. Green, amber and
  red mean good, mind this, and wrong or blocked in all three.
* **Overview** has a card each for upstream download and upload, system load
  and memory in use. Each shows the figure now and, underneath, a small graph
  of the last hour, drawn from zero; hover over it to read the value at a
  time. Load is given for the last 1, 5 and 15 minutes against the number of
  processor cores; memory in use leaves out what the system only holds as
  cache, and its graph is drawn against all the memory there is. The hour is
  kept in the service's memory, one point per half minute, so it starts
  afresh when the service restarts.

## Update

From the console: **System → Software** shows the installed and newest
versions and installs an update. From a root shell:

```bash
lignite update --check
```

```bash
lignite update
```

An update replaces one file, `/usr/local/bin/lignite` (the console is inside
it), and restarts the management daemon. The firewall, DHCP, DNS and the other
services are separate processes and keep running, so the network is not
interrupted. Before anything is replaced, the new binary must match the
release's SHA-256, run on this machine and report the expected version, and
accept the router's current configuration. The daemon also looks for a newer
release once a day and the console shows a marker when there is one; nothing
is installed automatically.

Every step is timed. The console shows the step in progress and how long it
has been on it, then how long the management service was away; `lignite
update` prints each step with its duration; and the daemon writes the same to
its log, along with how long re-activating the configuration took at start-up
and any activation step that took three seconds or more:

```bash
journalctl -u lignite -o short-precise | grep -E "update:|re-activated|took"
```

Downloads do not sit on a bad connection. A connection can crawl for its whole
life while the next one to the same server is fine, so the first three tries
give up on a transfer that stays under 100 kB/s for 6 seconds and start again
on a new connection; only the fourth and last is patient, for lines that really
are that slow. The installer and the blocklist downloads follow the same rule,
and an update that needed more than one connection says so in its steps.

The replaced binary is kept as `/usr/local/bin/lignite.previous`:

```bash
lignite update --rollback
```

Also: `lignite update --version v0.1.2` installs a specific release (older
ones included), and `lignite update --from /media/usb/lignite` takes the
release files (`lignite-x86_64-linux.tar.gz`, `SHA256SUMS`, `VERSION`) from a
directory instead of downloading them.

What `lignite update` does not do: change the systemd unit or install new
Debian packages. If a release needs either, its notes will say to re-run the
installer, which keeps the existing configuration and password. Debian's own
packages are updated the usual way with `apt`.

## How it works

```
/etc/lignite/config.json ──validate──▶ render ──▶ nftables.conf, 10-lignite-*.network,
        ▲                                         dnsmasq, unbound, smb.conf, suricata drop-in
        │                                                    │
   web console / CLI                               nft -f, networkctl, systemctl
```

* **One document.** Everything is in `config.json`
  ([schema](docs/API.md#config)). Networks double as firewall zones; rules
  refer to zones and, optionally, named hosts.
* **Validation first.** Nothing is written while an error stands: unknown
  zones, overlapping subnets, a change that would remove all management
  access, and any string that could smuggle directives into a generated file
  are all rejected.
* **Generations.** Each apply stores a numbered copy under
  `/var/lib/lignite/generations/`. `lignite rollback` returns to the one
  before.
* **Boot.** `/etc/nftables.conf` holds a complete ruleset that names no
  devices, so the firewall is up before the network. Once interfaces exist the
  daemon loads the same policy plus the flowtable (software fast path) and
  current portal sessions.
* **Default policy.** Forwarding and input are default-drop. LAN-side
  networks get DNS and DHCP from the router; the console and SSH are only
  opened on networks with `management: true`.

### Layout

| Path | What |
|---|---|
| [crates/lignite-core](crates/lignite-core) | config model, validation, generators. No I/O. |
| [crates/lignite](crates/lignite) | the `lignite` binary: daemon, API, apply engine, CLI |
| [ui](ui) | the web console (SolidJS + Three.js), embedded into the binary at build time |
| [install/install.sh](install/install.sh) | bootstrap installer |
| [scripts/build-release.sh](scripts/build-release.sh) | builds the release files |
| [docs/API.md](docs/API.md) | management API and config schema |
| [docs/PLUGINS.md](docs/PLUGINS.md) | writing a plugin: the manifest, the conversation, firewall requests |

The management daemon, API, apply engine and CLI are Rust. The console that
runs in the browser is the SolidJS/Three.js mockup, kept as designed and wired
to the API; it is compiled to static files and embedded in the Rust binary, so
the router runs no Node.js.

## Sharing a drive from another computer

Files on a drive carry the owners of the computer they came from: numbers,
which on the router may belong to nobody or to someone else. Someone who
signs in to a share on that drive is then refused folders that are not open
to everyone.

**File sharing → a share → Read and write files as the folder's owner**
deals with that without touching the drive:

* People still sign in with the share's accounts, and the share still
  decides who gets in and whether they may write.
* Once in, Samba reads and writes as whoever owns the share's folder. All of
  it is reachable, and what is saved has the same owner as the rest, so the
  drive is as it was when it goes back to its own computer.
* The owner is looked up when a configuration is applied and when a drive is
  mounted, and shown under the share. While the drive is away the share
  keeps what it last saw.
* An owner number with no account on the router gets one that cannot log in
  (`lignite-u1000`), and a group number a group (`lignite-g964`).
* It cannot be combined with access without a password: anyone on the
  network would have the owner's rights. A folder owned by root is never
  acted as. It does not apply to shares kept in S3.

Everyone let into such a share has the owner's rights in it. Changing
ownership or permissions on the drive itself is left to you: it rewrites
every file and the drive comes back to its own computer changed.

```
lignite share-owners             who each such share acts as
sudo lignite share-owners --refresh   look again now
```

`tests/sandbox/shares.sh` runs the real Samba server with the generated
settings over a folder owned by numbers no account has: someone who signs in
is refused without the setting, and with it reads everything and saves files
that belong to the folder's owner.

## The router's own name

The router has an address on every local network, and its name (`lignite`,
`lignite.lan`) is answered with the one on the network the question came
from. That matters because file sharing, the media server and the console
listen only on the networks they are switched on for: a machine given the
address of another network would be refused there. Machines on no local
network, and the router itself, are given every address.

`tests/sandbox/dns.sh` runs the real dnsmasq with the generated settings on a
router with two local networks and asks from a machine on each.

## Live data

The console does not ask the router for the same things over and over. It
keeps one WebSocket open (`/api/live`), tells the router what the page on
screen is showing, and is sent each of those things once and again only when
it changes. Changing pages changes the list; a hidden tab asks for nothing.

On the router, something is worked out only while a page showing it is open,
once however many tabs there are. What prompts it depends on the source:

* **Drives** come from the kernel's own events (`udevadm monitor`), so a
  drive shows up as it is plugged in.
* **Traffic** is sent after each sample the router takes anyway (every two
  seconds); **an update's progress**, at each step.
* **Anything you change in the console** is sent to every open page when the
  change is made.
* **The rest** (firewall counters, alerts, DNS statistics, the state of Tor,
  WireGuard, MiniDLNA and the like) has no event to wait for. The router
  looks at it every 5 to 10 seconds while a page is showing it, and sends it
  only if it differs.

The connection is for signed-in browsers and for the console's own page: a
page on another site cannot open one. It closes when the session ends, and is
reopened by itself after the router restarts. The `GET` requests in
[docs/API.md](docs/API.md) answer the same data to scripts.

The one place the console still asks repeatedly is while the router itself is
restarting (after an update, a restart or a power-off): there is nothing to
push from a router that is down, so the page tries every few seconds until it
answers again.

## Command line

```
lignite status                 what is applied, what is pending
lignite interfaces             physical network cards
lignite devices [--scan NET] [--web]
                               machines on the local networks: reserved, leased, seen;
                               --web also looks for their web pages
lignite wake DEVICE            send a Wake-on-LAN signal (name, address or MAC)
lignite check [FILE]           validate a configuration
lignite render [--out DIR]     show the files a configuration generates
lignite apply [FILE]           activate, then wait for confirmation
lignite confirm | rollback
lignite update [--check]       update Lignite itself, or only look for a newer release
lignite os [check|upgrade]     the operating system underneath, and its package updates
lignite services [--restart UNIT]
                               the services Lignite runs: state, running since; restart one
lignite traffic [--hours N] [--device X]
                               the history of connections: busiest machines, countries, sites
lignite passwd                 set the console password
lignite blocklists             download the DNS blocklists now
lignite smb-user list          the accounts that sign in to the file shares
lignite smb-user add NAME      create one (also: password NAME, remove NAME)
lignite s3-key set SHARE       store the access key of an S3-backed share
lignite ddns status            what dynamic DNS last published for each name
lignite wifi                   each Wi-Fi access point, whether it is on the air, and how many devices have joined
sudo lignite wifi passphrase NETWORK   store an access point's passphrase (prompted for; --remove takes it away)
lignite ddns secret NAME       store (or --remove) the password or token of NAME's account
lignite share-owners           who each share that acts as its folder's owner acts as
lignite drives                 list attached drives; mount DEVICE [FOLDER], unmount DEVICE, start-arrays
```

`--root DIR` makes any command work on a scratch directory, and `--dry-run`
writes files without running a system command.

## Develop

```bash
cd ui && npm ci && npm run build && cd ..
```

```bash
cargo test
```

```bash
cargo run -- daemon --demo --http 127.0.0.1:8080
```

Demo mode serves the console with a sample four-zone configuration and
invented traffic, needs no login, writes only under `./dev-root`, and runs no
system command. `cargo test` includes a test that loads the generated rulesets
with the real `nft` inside a throwaway network namespace.

Release files (`dist/`):

```bash
scripts/build-release.sh
```

Pushing a `v*` tag to `hinky-dev/lignite` runs the same build in a Debian 13
container and attaches the files to a GitHub release
([workflow](.github/workflows/release.yml)). To serve releases from CloudFront
instead, build with `RELEASE_BASE_URL=https://<distribution>/<path>` and sync
`dist/` to the bucket behind it.

## Status and limits

Version 0.2. Lignite runs a real network on Debian 13 (x86-64) with a 10 GbE
card. On Raspberry Pi OS, on Arch Linux and on 64-bit ARM it has been built
and checked in CI against those systems' own packages and programs, and
**has not yet run as a router on any of them**; expect to adjust details on
first boot there. Known gaps:

* **The ports to Arch Linux and Raspberry Pi OS** are checked as far as a
  container allows: service, account and package names against the system,
  and the generated dnsmasq, Unbound, Samba, Tor and nftables files against
  the programs that read them. What has not happened there is a real
  install, a first apply taking the network over, or the services actually
  running. On Arch, intrusion detection needs Suricata from outside the
  official repositories.
* **IPv6** is new and off by default. Its firewall behaviour is tested on a
  real kernel; getting addresses from a provider (router advertisements,
  DHCPv6 prefix delegation through `systemd-networkd`) has run against one
  provider, AT&T fiber, which delegates a single /64. A block rule that names a device by IPv4 address does not cover that
  device's IPv6 traffic (the configuration check warns). No IPv6 port
  forwards, none inside VPN tunnels, and the console itself is reached over
  IPv4.
* **Suricata** is started with Debian's stock `suricata.yaml` plus
  command-line overrides; the override syntax and the default IPS drop groups
  need checking against a running Suricata 7.
* **Release signing.** The installer and `lignite update` verify a SHA-256
  published next to the binary, which catches corruption but not a compromised
  release.
* **Updates are not self-healing.** If a new version starts but misbehaves,
  going back is a manual `lignite update --rollback`; the console's restart
  wait has not been exercised against a real service restart yet.
* **The release workflow has not run yet**, so there is no release for the
  installer to download until a `v*` tag is pushed and that build succeeds.
* **Several upstream networks are ranked, not watched.** The one with the
  lowest metric is used while its link is up; whether the internet can be
  reached through it is not tested, and no load is shared. No PPPoE, no
  hairpin NAT, no UPnP.
* **Wi-Fi as an upstream network** has been tried with real packets in a
  sandbox and in the console, not yet on a real Wi-Fi link. Lignite does not
  join Wi-Fi networks itself.
* **A Wi-Fi access point** has not yet run on a real radio. Its settings are
  read by a real `hostapd` on Debian and Arch in the tests, and on simulated
  radios a device joins it with the passphrase, where the test machine's
  kernel has them. No WPA3, no radar-detection channels, no bridging.
* **Tor** has been tested against a stand-in, not by carrying real traffic
  through the Tor network from a router. Bridges and pluggable transports for
  censored networks are not configurable yet.
* **People** (accounts for the file shares) are made against a real Samba
  server in the automated tests, not yet on a router. Switching an account
  off without removing it is not offered.
* **A rule made from an address** names that one address. A site that
  answers from many addresses needs its name blocked instead, which the same
  dialog offers; whole countries and companies cannot be blocked yet. A rule
  about an IPv6 address covers a network, not one machine.
* **S3 shares and discovery** have not run on a router. The mount is tested
  with real `rclone` against a stand-in, not against AWS and not through
  Samba; the discovery daemons' configuration is untested.
* **Receive buffer sizing** is tested for what it generates and decides, not
  on a card: no machine here has a port whose ring can be changed.
* **SSH keys** are tested against a real OpenSSH server, not yet on a
  router. If another file under `/etc/ssh/sshd_config.d/` already sets
  `AuthorizedKeysFile`, it wins and Lignite reports that its keys are not
  being read.
* **Devices and Wake-on-LAN** are tested on a virtual network, not yet on a
  router with real machines. Machines are found by IPv4 only; a scan is
  limited to networks of 254 addresses or fewer.
* **The media server** has run only in its test (real MiniDLNA, on a virtual
  network), not on a router and not with a real television. Installing it
  holds its service back until Lignite's settings are in place; that step has
  not run on Debian yet.
* **Dynamic DNS** has run only in its test (real `ddclient` against a
  stand-in over TLS, with the "dyndns2" protocol). Cloudflare, DuckDNS and
  No-IP are generated from `ddclient` 3.11's documentation and have not been
  tried against the services. The address always comes from the upstream
  port: a router behind another router cannot publish its public address.
* **Shares acting as their folder's owner** are tested against a real Samba
  server, not yet on a router. Connections that are already open keep the
  owner they started with until they reconnect.
* **The router's name per network** is tested with a real dnsmasq between
  virtual networks, not yet on a router. It is IPv4 only: the name has no
  IPv6 address.
* **Live data** is tested against a running daemon and in a browser, not yet
  on a router. The kernel's drive events are tested with a stand-in for
  `udevadm`; a real drive being plugged in has not been observed.
* **Attached drives** have run only in their test, on disk images, not yet
  with a real drive on a router, and pulling a drive out while it is mounted
  has not been tried. NTFS is mounted with the kernel's `ntfs3` driver and
  has not been tried either. Drives are not mounted again after a
  restart. LVM is not activated; logical volumes that are already active can
  be mounted. Only arrays `mdadm` can assemble by itself are started.
* **Web pages on devices** are looked for over IPv4 and on ten usual ports
  only; a device with its page elsewhere is not found. Vendor names need
  Debian's `ieee-data` package.
* **Captive portal** identifies clients by IPv4 address and redirects plain
  HTTP; it does not implement the RFC 8908 API.
* **Console TLS** is a self-signed certificate generated on first start.

## License

Lignite is open source under the [Apache License, Version 2.0](LICENSE): you
may use, change and share it, including commercially, with the notices kept.
It comes as it is, without warranty of any kind, and its authors are not
liable for what comes of using it; the licence says so at length.

The name and the mark are not licensed with the code.

A release is built from other people's work as well: about 170 Rust crates
and the console's libraries and fonts, all under permissive licences (MIT,
Apache 2.0, BSD, ISC, the Open Font License). Their notices and licence texts
travel with every release, as `THIRD-PARTY-NOTICES.txt` beside the binary in
the archive and behind **Licences** at the foot of the console.
`scripts/third-party-notices.py` gathers them from what a build uses. The
programs Lignite drives (nftables, dnsmasq, Unbound, Samba and the rest) are
the system's own packages under their own licences; Lignite runs them and
contains none of them. The tables of countries and companies for the traffic
history are downloaded by the router from DB-IP under Creative Commons
Attribution 4.0 and are not part of Lignite either.
