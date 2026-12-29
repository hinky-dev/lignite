#!/usr/bin/env python3
"""Plays a local network for tests/sandbox/devices.sh, inside a private
network namespace.

Two virtual Ethernet ports are created with their other ends held by this
script: `lan0`, a local network with two pretend machines on it, and `wan0`,
the upstream side. Every frame the kernel sends out of either port is read
here, so the test sees exactly what would be on the wire: the wake signal, the
ARP questions Lignite's discovery causes, the connection attempts made when
looking for web pages, and that nothing of any of them leaves on the upstream
side.

    devices.py <lignite binary> <scratch dir>
"""
import fcntl
import json
import os
import secrets
import signal
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

LIGNITE, WORK = sys.argv[1], sys.argv[2]
ROOT = os.path.join(WORK, "root")
ROUTER = "192.168.50.1"
# The desk machine has a manufacturer's address (the others have invented
# ones) and answers on two web ports.
DESK = ("192.168.50.20", "00:16:3e:00:00:20")
DESK_WEB = [80, 8080]
SLEEPER = ("192.168.50.30", "52:54:00:00:00:30")
LEASED = ("192.168.50.140", "52:54:00:00:00:40")
PORT = 18490
API = f"http://127.0.0.1:{PORT}"

failed = False


def check(label, ok, detail=""):
    global failed
    print(f"    {'ok  ' if ok else 'FAIL'}  {label}" + (f"\n          {detail}" if detail and not ok else ""), flush=True)
    failed = failed or not ok


def sh(*args, check_status=True):
    done = subprocess.run(args, capture_output=True, text=True)
    if check_status and done.returncode != 0:
        raise SystemExit(f"{' '.join(args)} failed: {done.stderr.strip() or done.stdout.strip()}")
    return done


def lignite(*args):
    return subprocess.run([LIGNITE, "--root", ROOT, *args], capture_output=True, text=True)


def mac_bytes(mac):
    return bytes(int(part, 16) for part in mac.split(":"))


def ip_bytes(address):
    return bytes(int(part) for part in address.split("."))


class Port:
    """One end of a virtual Ethernet port; the kernel holds the other."""

    def __init__(self, name):
        self.name = name
        self.fd = os.open("/dev/net/tun", os.O_RDWR)
        fcntl.ioctl(self.fd, 0x400454CA, struct.pack("16sH", name.encode(), 0x0002 | 0x1000))  # TUNSETIFF, IFF_TAP | IFF_NO_PI
        self.frames = []
        self.lock = threading.Lock()
        # Pretend machines: address -> hardware address. Silent ones are asleep.
        self.machines = {}
        self.asleep = set()
        # address -> ports that accept a connection; every other port refuses.
        self.web = {}
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        while True:
            frame = os.read(self.fd, 4096)
            with self.lock:
                self.frames.append(frame)
            # An ARP question for one of the pretend machines gets its answer.
            if frame[12:14] == b"\x08\x06" and frame[20:22] == b"\x00\x01":
                target = ".".join(str(b) for b in frame[38:42])
                mac = self.machines.get(target)
                if mac and target not in self.asleep:
                    me = mac_bytes(mac)
                    reply = frame[6:12] + me + b"\x08\x06" + b"\x00\x01\x08\x00\x06\x04\x00\x02" + me + frame[38:42] + frame[22:28] + frame[28:32]
                    os.write(self.fd, reply)
            # A connection attempt to a pretend machine is accepted or refused.
            segment = tcp(frame)
            if segment and segment["to"] in self.machines and segment["to"] not in self.asleep:
                if segment["flags"] == 0x02:
                    accepted = segment["port"] in self.web.get(segment["to"], ())
                    os.write(self.fd, tcp_reply(frame, self.machines[segment["to"]], 0x12 if accepted else 0x14, 1000, segment["seq"] + 1))
                elif segment["flags"] & 0x01:  # the router hangs up: so does the machine
                    os.write(self.fd, tcp_reply(frame, self.machines[segment["to"]], 0x14, segment["ack"], segment["seq"] + 1))

    def take(self):
        with self.lock:
            frames, self.frames = self.frames, []
        return frames

    def peek(self):
        with self.lock:
            return list(self.frames)


def udp(frame):
    """(destination address, destination port, payload, destination MAC, source address) of an IPv4 UDP frame."""
    if frame[12:14] != b"\x08\x00" or frame[23] != 17:
        return None
    header = 14 + (frame[14] & 0x0F) * 4
    length = struct.unpack("!H", frame[header + 4:header + 6])[0]
    return (".".join(str(b) for b in frame[30:34]), struct.unpack("!H", frame[header + 2:header + 4])[0], frame[header + 8:header + length], frame[0:6], ".".join(str(b) for b in frame[26:30]))


def tcp(frame):
    """The parts of an IPv4 TCP frame the test looks at."""
    if frame[12:14] != b"\x08\x00" or frame[23] != 6:
        return None
    header = 14 + (frame[14] & 0x0F) * 4
    source, port, seq, ack = struct.unpack("!HHII", frame[header:header + 12])
    return {"to": ".".join(str(b) for b in frame[30:34]), "port": port, "from_port": source, "seq": seq, "ack": ack, "flags": frame[header + 13] & 0x3F}


def checksum(data):
    if len(data) % 2:
        data += b"\x00"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return ~total & 0xFFFF


def tcp_reply(frame, mac, flags, seq, ack):
    """An answer to a TCP segment, from the machine it was sent to."""
    segment = tcp(frame)
    machine, router = frame[30:34], frame[26:30]
    body = struct.pack("!HHIIBBHHH", segment["port"], segment["from_port"], seq & 0xFFFFFFFF, ack & 0xFFFFFFFF, 5 << 4, flags, 65535, 0, 0)
    body = body[:16] + struct.pack("!H", checksum(machine + router + struct.pack("!BBH", 0, 6, len(body)) + body)) + body[18:]
    ip = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(body), 0, 0x4000, 64, 6, 0) + machine + router
    ip = ip[:10] + struct.pack("!H", checksum(ip)) + ip[12:]
    return frame[6:12] + mac_bytes(mac) + b"\x08\x00" + ip + body


def udp_frame(source, to_mac, to_address, source_port, port, payload):
    """A UDP datagram as a machine (address, hardware address) would put it on the wire."""
    address, mac = source
    datagram = struct.pack("!HHHH", source_port, port, 8 + len(payload), 0) + payload
    ip = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(datagram), 0, 0, 255, 17, 0) + ip_bytes(address) + ip_bytes(to_address)
    ip = ip[:10] + struct.pack("!H", checksum(ip)) + ip[12:]
    return mac_bytes(to_mac) + mac_bytes(mac) + b"\x08\x00" + ip + datagram


def bonjour(source, service, instance, text):
    """A Bonjour announcement: one service, with one line of text about it."""
    def name(dotted):
        return b"".join(bytes([len(label)]) + label.encode() for label in dotted.split(".")) + b"\x00"
    target = name(f"{instance}.{service}.local")
    entry = bytes([len(text)]) + text.encode()
    message = struct.pack("!HHHHHH", 0, 0x8400, 0, 2, 0, 0)
    message += name(f"{service}.local") + struct.pack("!HHIH", 12, 1, 4500, len(target)) + target
    message += target + struct.pack("!HHIH", 16, 0x8001, 4500, len(entry)) + entry
    return udp_frame(source, "01:00:5e:00:00:fb", "224.0.0.251", 5353, 5353, message)


def upnp(source, kind, location):
    """A UPnP announcement of one device type, pointing at a description page."""
    text = f"NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nCACHE-CONTROL: max-age=1800\r\nLOCATION: {location}\r\nNT: urn:schemas-upnp-org:device:{kind}:1\r\nNTS: ssdp:alive\r\nSERVER: Linux/5.4 UPnP/1.0 Test/1.0\r\nUSN: uuid:1234::urn:schemas-upnp-org:device:{kind}:1\r\n\r\n"
    return udp_frame(source, "01:00:5e:7f:ff:fa", "239.255.255.250", 50000, 1900, text.encode())


def questions(frames):
    """What the router asked the network at large: (group, port, payload) of each question."""
    return [(u[0], u[1], u[2]) for u in map(udp, frames) if u and (u[0], u[1]) in (("224.0.0.251", 5353), ("239.255.255.250", 1900))]


def connection_attempts(frames):
    """(address, port) of every new connection in the frames."""
    return [(t["to"], t["port"]) for t in map(tcp, frames) if t and t["flags"] == 0x02]


def wake_signals(frames, mac):
    magic = b"\xff" * 6 + mac_bytes(mac) * 16
    return [u for u in map(udp, frames) if u and u[1] == 9 and u[2] == magic]


def arp_targets(frames):
    return {".".join(str(b) for b in f[38:42]) for f in frames if f[12:14] == b"\x08\x06" and f[20:22] == b"\x00\x01"}


def leaked(frames):
    """Frames on the upstream side that this feature must never cause."""
    probes = [u for u in map(udp, frames) if u and u[1] in (9, 33434, 5353, 1900)]
    return probes or [t for t in arp_targets(frames) if t.startswith("192.168.50.")] or [c for c in connection_attempts(frames) if c[0].startswith("192.168.50.")]


class Console:
    """A signed-in session with the management API."""

    def __init__(self):
        self.cookie = None

    def call(self, path, body=None, header=True, cookie=True):
        request = urllib.request.Request(API + path, data=None if body is None else json.dumps(body).encode(), method="GET" if body is None else "POST")
        if body is not None:
            request.add_header("Content-Type", "application/json")
            if header:
                request.add_header("X-Lignite", "1")
        if cookie and self.cookie:
            request.add_header("Cookie", self.cookie)
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                if response.headers.get("Set-Cookie"):
                    self.cookie = response.headers["Set-Cookie"].split(";")[0]
                return response.status, json.loads(response.read() or b"{}")
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"{}")

    def devices(self):
        status, body = self.call("/api/devices")
        return {d["mac"]: d for d in body.get("devices", [])} if status == 200 else {}


def wait_for(seconds, probe):
    deadline = time.time() + seconds
    while time.time() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(0.5)
    return probe()


def main():
    sh("ip", "link", "set", "lo", "up")
    lan, wan = Port("lan0"), Port("wan0")
    lan.machines = {DESK[0]: DESK[1], SLEEPER[0]: SLEEPER[1]}
    lan.web = {DESK[0]: set(DESK_WEB)}
    # The list of who makes which network cards, as the OS package provides it.
    os.makedirs(os.path.join(ROOT, "usr/share/hwdata"), exist_ok=True)
    with open(os.path.join(ROOT, "usr/share/hwdata/oui.txt"), "w") as f:
        f.write("OUI/MA-L\t\t\tOrganization\n\n00-16-3E   (hex)\t\tXensource, Inc.\n00163E     (base 16)\t\tXensource, Inc.\n")
    sh("ip", "addr", "add", f"{ROUTER}/24", "dev", "lan0")
    sh("ip", "addr", "add", "203.0.113.2/24", "dev", "wan0")
    for name in ("lan0", "wan0"):
        sh("ip", "link", "set", name, "up")
    sh("ip", "route", "add", "default", "via", "203.0.113.1")
    # Shorter ARP timers than a real network's, so the test takes seconds, not minutes.
    sh("ip", "ntable", "change", "name", "arp_cache", "dev", "lan0", "base_reachable", "3000", "delay_probe", "1000", "retrans", "300")

    done = lignite("--dry-run", "init", "--wan", "wan0", "--lan", "lan0", "--lan-address", f"{ROUTER}/24")
    if done.returncode != 0:
        raise SystemExit(f"lignite init failed: {done.stderr}")
    # Devices are to be told apart by what they say about themselves.
    path = os.path.join(ROOT, "etc/lignite/config.json")
    with open(path) as f:
        config = json.load(f)
    config["devices"] = {"identify": True}
    with open(path, "w") as f:
        json.dump(config, f)
    leases = os.path.join(ROOT, "var/lib/misc/dnsmasq.leases")
    os.makedirs(os.path.dirname(leases), exist_ok=True)
    with open(leases, "w") as f:
        f.write(f"{int(time.time()) + 3600} {LEASED[1]} {LEASED[0]} laptop *\n")
    time.sleep(1)
    lan.take(), wan.take()

    print("== the wake signal, as it appears on the wire")
    done = lignite("wake", "52-54-00-00-00-30", "--network", "LAN")
    time.sleep(0.5)
    frames = lan.take()
    signals = wake_signals(frames, SLEEPER[1])
    check("lignite wake succeeds", done.returncode == 0 and "Wake signal sent to 52:54:00:00:00:30 on LAN" in done.stdout, done.stdout + done.stderr)
    check("three copies go out on the local network", len(signals) == 3, f"{len(signals)} found among {len(frames)} frames")
    check("as an Ethernet broadcast", bool(signals) and all(s[3] == b"\xff" * 6 and s[0] == "255.255.255.255" for s in signals))
    check("from the router's address on that network", bool(signals) and all(s[4] == ROUTER for s in signals))
    done = lignite("wake", "52:54:00:00:00:77")
    time.sleep(0.5)
    check("a machine never seen is woken on every local network", done.returncode == 0 and len(wake_signals(lan.take(), "52:54:00:00:00:77")) == 3, done.stdout + done.stderr)
    check("refuses the upstream network", lignite("wake", SLEEPER[1], "--network", "WAN").returncode != 0)
    check("refuses what is not a hardware address", lignite("wake", "ff:ff:ff:ff:ff:ff").returncode != 0 and lignite("wake", "nobody").returncode != 0)
    check("--dry-run sends nothing", lignite("--dry-run", "wake", SLEEPER[1]).returncode == 0 and not wake_signals(lan.take(), SLEEPER[1]))

    print("== finding machines that never asked for an address")
    before = lignite("devices").stdout
    check("nothing but the lease is known at first", DESK[1] not in before and SLEEPER[1] not in before and LEASED[1] in before, before)
    done = lignite("devices", "--scan")  # no network named: every local network
    listing = {line.split()[2]: line for line in done.stdout.splitlines() if len(line.split()) > 4}
    asked = arp_targets(lan.take())
    check("a scan of every local network asks every address", len([a for a in asked if a.startswith("192.168.50.")]) >= 253 and "Asked 253 addresses on LAN" in done.stderr, f"{len(asked)} addresses asked; {done.stderr.strip()}")
    check("a scan of one named network works too", lignite("devices", "--scan", "LAN").returncode == 0)
    check("the machine with a fixed address is found", DESK[1] in listing and DESK[0] in listing[DESK[1]] and "online" in listing[DESK[1]], done.stdout + done.stderr)
    check("and listed as setting its own address", "static" in listing.get(DESK[1], ""))
    check("the second machine is found", "online" in listing.get(SLEEPER[1], ""))
    check("the leased machine is listed by name, never seen", "laptop" in listing.get(LEASED[1], "") and "never seen" in listing.get(LEASED[1], "") and "dhcp" in listing.get(LEASED[1], ""), listing.get(LEASED[1], "(missing)"))
    check("nothing else is invented", len(listing) == 3, done.stdout)
    check("a network that is not local cannot be scanned", lignite("devices", "--scan", "WAN").returncode != 0)
    lan.take()
    done = lignite("devices", "--web")
    lines = {line.split()[2]: line for line in done.stdout.splitlines() if len(line.split()) > 4}
    check("devices --web shows the web pages it finds, and the vendor", "web: 80,8080" in lines.get(DESK[1], "") and "Xensource" in lines.get(DESK[1], "") and "web: none" in lines.get(SLEEPER[1], "") and "Private address" in lines.get(SLEEPER[1], ""), done.stdout + done.stderr)
    check("and leaves a machine that is off alone", "web:" not in lines.get(LEASED[1], "web:") and not [c for c in connection_attempts(lan.take()) if c[0] == LEASED[0]], lines.get(LEASED[1], "(missing)"))

    print("== the console's view, through the running service")
    password = secrets.token_urlsafe(12)
    done = subprocess.run([LIGNITE, "--root", ROOT, "passwd", "--stdin"], input=password + "\n", capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"lignite passwd failed: {done.stderr}")
    log = open(os.path.join(WORK, "daemon.log"), "w")
    daemon = subprocess.Popen([LIGNITE, "--root", ROOT, "daemon", "--http", f"127.0.0.1:{PORT}"], stdout=log, stderr=subprocess.STDOUT)
    try:
        console = Console()
        if not wait_for(20, lambda: console.call("/api/session")[0] == 200):
            raise SystemExit("the daemon did not start; see daemon.log")
        check("the list needs a signed-in session", console.call("/api/devices")[0] == 401)
        check("signing in works", console.call("/api/login", {"password": password})[0] == 200)

        both = lambda: (lambda d: d if d.get(DESK[1], {}).get("online") and d.get(SLEEPER[1], {}).get("online") else None)(console.devices())
        devices = wait_for(30, both) or console.devices()
        check("both machines are online", bool(both()), json.dumps(devices, indent=1))
        desk = devices.get(DESK[1], {})
        check("with address, network and how they are addressed", (desk.get("address"), desk.get("zone"), desk.get("addressing")) == (DESK[0], "LAN", "static"), json.dumps(desk))
        check("the lease is listed with its name", devices.get(LEASED[1], {}).get("name") == "laptop" and devices[LEASED[1]].get("addressing") == "dhcp" and not devices[LEASED[1]].get("online"))
        status, body = console.call("/api/devices/scan", {"network": "LAN"})
        check("a scan from the console reports who answered", status == 200 and body.get("asked") == 253 and body.get("online") == 2, f"{status} {body}")
        check("a second scan straight away is turned down", console.call("/api/devices/scan", {"network": "LAN"})[0] == 429)
        check("the upstream network cannot be scanned", console.call("/api/devices/scan", {"network": "WAN"})[0] == 400)
        store = os.path.join(ROOT, "var/lib/lignite/devices.json")
        check("the router writes down who it saw", wait_for(15, lambda: os.path.exists(store)) and SLEEPER[1] in open(store).read() and DESK[1] in open(store).read())
        check("in a file only root can read", os.path.exists(store) and oct(os.stat(store).st_mode & 0o777) == "0o600")

        print("== looking for web pages on machines")
        check("the vendor of a network card is named from the OS list", (desk.get("vendor"), devices.get(SLEEPER[1], {}).get("vendor")) == ("Xensource", "Private address"), f"{desk.get('vendor')} / {devices.get(SLEEPER[1], {}).get('vendor')}")
        check("nothing is said about web pages before the router has looked", desk.get("ports") is None and "ports" in desk, json.dumps(desk))
        lan.take()
        status, body = console.call("/api/devices/ports", {})
        attempts = connection_attempts(lan.take())
        usual = body.get("ports", [])
        check("the router looks at every machine that is online", status == 200 and body.get("checked") == 2, f"{status} {body}")
        check("trying the usual web ports on each, and nothing else", len(usual) == 10 and all(sorted({p for a, p in attempts if a == m}) == sorted(usual) for m in (DESK[0], SLEEPER[0])) and {a for a, p in attempts} == {DESK[0], SLEEPER[0]}, f"{sorted(set(attempts))}")
        devices = console.devices()
        check("the ports that answered are listed", devices.get(DESK[1], {}).get("ports") == DESK_WEB and bool(devices[DESK[1]].get("portsChecked")), json.dumps(devices.get(DESK[1])))
        check("a machine with no web page is listed with none", devices.get(SLEEPER[1], {}).get("ports") == [], json.dumps(devices.get(SLEEPER[1])))
        check("a machine that is off is not looked at", devices.get(LEASED[1], {}).get("ports") is None)
        check("looking again straight away is turned down", console.call("/api/devices/ports", {})[0] == 429)
        lan.web[DESK[0]] = {443}
        status, body = console.call("/api/devices/ports", {"mac": DESK[1].upper()})
        check("one machine can be looked at again by itself", status == 200 and body.get("checked") == 1 and console.devices().get(DESK[1], {}).get("ports") == [443], f"{status} {body} {console.devices().get(DESK[1], {}).get('ports')}")
        check("a bad address is refused", console.call("/api/devices/ports", {"mac": "not-a-mac"})[0] == 400)
        check("looking needs the console's request header", console.call("/api/devices/ports", {"mac": DESK[1]}, header=False)[0] == 403)
        check("looking needs a signed-in session", console.call("/api/devices/ports", {"mac": DESK[1]}, cookie=False)[0] == 401)

        print("== telling devices apart by what they say")
        kind = lambda mac: (lambda d: (d.get("kind"), d.get("kindFrom"), d.get("detail")))(console.devices().get(mac, {}))
        lan.take()
        # A look at the network ran a moment ago, so the router makes this one wait a few seconds.
        status, body = wait_for(15, lambda: (lambda r: r if r[0] == 200 else None)(console.call("/api/devices/scan", {}))) or (0, {})
        asked = questions(lan.take())
        check("a scan also asks, once by Bonjour and once by UPnP, what is out there on the local network", status == 200 and sum(q[1] == 5353 and b"_services" in q[2] for q in asked) == 1 and sum(q[1] == 1900 and q[2].startswith(b"M-SEARCH") for q in asked) == 1, f"{status} {str(asked)[:300]}")
        check("before anything is heard, a kind is at most a guess from the name", kind(DESK[1])[0] is None and kind(LEASED[1])[:2] == ("computer", "name"), f"{kind(DESK[1])} {kind(LEASED[1])}")
        lan.take()
        os.write(lan.fd, bonjour(DESK, "_ipp._tcp", "Office printer", "ty=Brother HL-L2350DW series"))
        check("a machine that announces a printer by Bonjour is listed as one, with its model", bool(wait_for(10, lambda: kind(DESK[1]) == ("printer", "announcement", "Brother HL-L2350DW series"))), json.dumps(console.devices().get(DESK[1])))
        check("and the list says what it heard", any("_ipp._tcp" in c for c in console.devices().get(DESK[1], {}).get("clues", [])))
        os.write(lan.fd, upnp(SLEEPER, "MediaRenderer", f"http://{SLEEPER[0]}:49152/description.xml"))
        check("a machine that announces a media player by UPnP is listed as a television", bool(wait_for(10, lambda: kind(SLEEPER[1])[:2] == ("tv", "announcement"))), json.dumps(console.devices().get(SLEEPER[1])))
        time.sleep(1)
        check("the router asks that machine for the description page it pointed to", (SLEEPER[0], 49152) in connection_attempts(lan.peek()), str(connection_attempts(lan.peek())))
        # Announcements that point elsewhere, or come from elsewhere, are not followed and not believed.
        os.write(lan.fd, upnp(DESK, "MediaServer", "http://192.168.50.99:8080/description.xml"))
        os.write(lan.fd, upnp(DESK, "MediaServer", "http://203.0.113.1/description.xml"))
        os.write(lan.fd, bonjour(("10.9.9.9", "52:54:00:00:00:99"), "_axis-video._tcp", "Stranger", "md=Camera"))
        os.write(wan.fd, bonjour(("203.0.113.50", "52:54:00:00:00:98"), "_axis-video._tcp", "Outsider", "md=Camera"))
        os.write(wan.fd, upnp(("203.0.113.50", "52:54:00:00:00:98"), "MediaRenderer", "http://203.0.113.50/description.xml"))
        time.sleep(2)
        attempts = connection_attempts(lan.take()) + connection_attempts(wan.peek())
        elsewhere = [a for a in attempts if a[0] in ("192.168.50.99", "203.0.113.1", "203.0.113.50", "10.9.9.9") or (a[0] == DESK[0] and a[1] not in DESK_WEB + [443])]
        check("a description page is only ever fetched from the machine that advertised it", not elsewhere, str(attempts))
        devices = console.devices()
        check("what strangers and the upstream side announce is not taken in", len(devices) == 3 and not any(d.get("kind") == "camera" for d in devices.values()) and kind(DESK[1])[0] == "printer", json.dumps({m: d.get("kind") for m, d in devices.items()}))
        # What the DHCP server passes on about a request for an address.
        noted = subprocess.run([LIGNITE, "--root", ROOT, "dhcp-event", "add", LEASED[1], LEASED[0], "laptop"], capture_output=True, text=True, env={**os.environ, "DNSMASQ_VENDOR_CLASS": "MSFT 5.0", "DNSMASQ_REQUESTED_OPTIONS": "1,3,6,15,31,33,43,44,46,47,119,121,249,252"})
        check("the DHCP server's note of a request is taken quietly", noted.returncode == 0 and not noted.stdout and not noted.stderr, noted.stdout + noted.stderr)
        check("and tells the kind and the system, more surely than the name did", bool(wait_for(25, lambda: kind(LEASED[1]) == ("computer", "request", "Windows"))), json.dumps(console.devices().get(LEASED[1])))
        odd = subprocess.run([LIGNITE, "--root", ROOT, "dhcp-event", "tftp", "12", "/srv/file"], capture_output=True, text=True)
        check("a call it does not understand does not upset the DHCP server", odd.returncode == 0 and subprocess.run([LIGNITE, "--root", ROOT, "dhcp-event"], capture_output=True).returncode == 0, odd.stderr)
        # What the administrator says outranks all of it.
        status, body = console.call("/api/devices/kind", {"mac": DESK[1].upper(), "kind": "storage"})
        check("saying what a machine is overrides what was worked out", status == 200 and kind(DESK[1])[:2] == ("storage", "label") and console.devices()[DESK[1]].get("label") == "storage", f"{status} {body}")
        check("and taking it back has the router work it out again", console.call("/api/devices/kind", {"mac": DESK[1], "kind": None})[0] == 200 and kind(DESK[1])[:2] == ("printer", "announcement"))
        check("a kind Lignite does not know is refused", console.call("/api/devices/kind", {"mac": DESK[1], "kind": "toaster"})[0] == 400 and console.call("/api/devices/kind", {"mac": "nobody", "kind": "tv"})[0] == 400)
        check("saying so needs the console's request header and a signed-in session", console.call("/api/devices/kind", {"mac": DESK[1], "kind": "tv"}, header=False)[0] == 403 and console.call("/api/devices/kind", {"mac": DESK[1], "kind": "tv"}, cookie=False)[0] == 401)
        console.call("/api/devices/kind", {"mac": SLEEPER[1], "kind": "speaker"})

        print("== a machine goes to sleep and is woken")
        lan.asleep.add(SLEEPER[0])
        asleep = lambda: (lambda d: d if d.get(SLEEPER[1]) and not d[SLEEPER[1]]["online"] else None)(console.devices())
        devices = wait_for(60, asleep) or console.devices()
        check("it is shown as offline once it stops answering", bool(asleep()), json.dumps(devices.get(SLEEPER[1])))
        check("but stays in the list, with when it was last seen", bool(devices.get(SLEEPER[1], {}).get("lastSeen")) and devices[SLEEPER[1]].get("address") == SLEEPER[0])
        check("the other machine is still online", devices.get(DESK[1], {}).get("online") is True, json.dumps(devices.get(DESK[1])))
        lan.take()
        status, body = console.call("/api/devices/wake", {"mac": SLEEPER[1].upper()})
        time.sleep(0.5)
        check("the console's Wake sends the signal on the machine's network", status == 200 and body.get("networks") == ["LAN"] and body.get("sent") is True and len(wake_signals(lan.take(), SLEEPER[1])) == 3, f"{status} {body}")
        lan.asleep.discard(SLEEPER[0])
        check("it is shown as online again after it wakes", bool(wait_for(40, lambda: console.devices().get(SLEEPER[1], {}).get("online"))), json.dumps(console.devices().get(SLEEPER[1])))
        check("Wake refuses a bad address", console.call("/api/devices/wake", {"mac": "not-a-mac"})[0] == 400)
        check("Wake refuses the upstream network", console.call("/api/devices/wake", {"mac": SLEEPER[1], "network": "WAN"})[0] == 400)
        check("Wake needs the console's request header", console.call("/api/devices/wake", {"mac": SLEEPER[1]}, header=False)[0] == 403)
        check("Wake needs a signed-in session", console.call("/api/devices/wake", {"mac": SLEEPER[1]}, cookie=False)[0] == 401)

        status, body = console.call("/api/devices/scan", {})
        check("a scan with no network named covers every local network", status == 200 and body.get("networks") == ["LAN"] and body.get("skipped") == [] and body.get("asked") == 253 and body.get("online") == 2, f"{status} {body}")

        print("== forgetting")
        os.remove(leases)
        time.sleep(0.2)
        first = console.call("/api/devices/forget", {"mac": LEASED[1]})
        check("a remembered machine can be forgotten", first == (200, {"ok": True, "forgotten": True}), str(first))
        check("once", console.call("/api/devices/forget", {"mac": LEASED[1]})[1].get("forgotten") is False)
        check("and is gone from the list", LEASED[1] not in console.devices() and DESK[1] in console.devices())
    finally:
        daemon.send_signal(signal.SIGTERM)
        try:
            daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            daemon.kill()
        log.close()

    print("== after a restart")
    lan.asleep.update((DESK[0], SLEEPER[0]))
    sh("ip", "neigh", "flush", "dev", "lan0")
    after = lignite("devices").stdout
    check("machines that are off are still listed, so they can be woken", DESK[1] in after and SLEEPER[1] in after and "last seen" in after and LEASED[1] not in after, after)
    kinds = {line.split()[2]: line.split("kind: ")[1] for line in after.splitlines() if "kind: " in line}
    check("what they said about themselves, and what was said about them, is remembered", kinds.get(DESK[1]) == "printer (announcement)" and kinds.get(SLEEPER[1]) == "speaker (label)", after)
    done = lignite("wake", "192.168.50.30")
    time.sleep(0.5)
    check("and can be woken by address", done.returncode == 0 and len(wake_signals(lan.take(), SLEEPER[1])) == 3, done.stdout + done.stderr)

    print("== the upstream side")
    upstream = wan.take()
    check("no wake signal, probe, announcement question or question about local addresses left on it", not leaked(upstream), str(leaked(upstream))[:300])

    print()
    print("devices sandbox: all checks passed" if not failed else "devices sandbox: FAILURES above")
    if failed:
        print("--- daemon log:")
        print("".join(open(os.path.join(WORK, "daemon.log")).readlines()[-25:]))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
