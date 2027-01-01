#!/usr/bin/env python3
"""Pushes real IPv6 (and IPv4) packets through Lignite's generated firewall,
on a real kernel, for tests/sandbox/ipv6.sh.

Inside a private network namespace five virtual Ethernet ports are created
with their far ends held here: `wan0` (upstream), `lan0` (a local network
that takes part in IPv6), `lab0` (a local network opted out of IPv6),
`guest0` (a local network behind the guest portal) and `wifi0` (a port with
an address that is none of Lignite's networks, like the Wi-Fi link a machine
is set up over). The namespace is the
router: it has forwarding on and the ruleset Lignite generated loaded.
Packets are written into one port as if a machine had sent them, and every
frame the kernel sends out of any port is read back, so each check is about
what actually crossed the router.

With IPv6 there is no address translation, so what this test establishes is
the whole protection of the devices behind the router.

    ipv6.py <lignite binary> <scratch dir>
"""
import fcntl
import json
import os
import struct
import subprocess
import sys
import threading
import time

LIGNITE, WORK = sys.argv[1], sys.argv[2]
ROOT = os.path.join(WORK, "root")

# The pretend world.
INTERNET6, UPSTREAM6, ROUTER_WAN6 = "2001:db8:9::9", "2001:db8:ffff::1", "2001:db8:ffff::2"
LAN_DEV6, ROUTER_LAN6 = "2001:db8:1::50", "2001:db8:1::1"
LAB_DEV6, ROUTER_LAB6 = "2001:db8:2::50", "2001:db8:2::1"
GUEST_DEV6, ROUTER_GUEST6 = "2001:db8:3::50", "2001:db8:3::1"
WIFI_DEV6, ROUTER_WIFI6 = "2001:db8:4::50", "2001:db8:4::1"
INTERNET4, UPSTREAM4, ROUTER_WAN4 = "198.51.100.9", "203.0.113.1", "203.0.113.2"
LAN_DEV4, ROUTER_LAN4 = "192.168.50.50", "192.168.50.1"
MAC = {"upstream": "02:00:00:00:00:01", "lan": "02:00:00:00:01:50", "lab": "02:00:00:00:02:50", "guest": "02:00:00:00:03:50", "wifi": "02:00:00:00:04:50"}

failed = False


def check(label, ok, detail=""):
    global failed
    print(f"    {'ok  ' if ok else 'FAIL'}  {label}" + (f"\n          {detail}" if detail and not ok else ""), flush=True)
    failed = failed or not ok


def sh(*args):
    done = subprocess.run(args, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{' '.join(args)} failed: {done.stderr.strip() or done.stdout.strip()}")
    return done.stdout


def lignite(*args):
    return subprocess.run([LIGNITE, "--root", ROOT, *args], capture_output=True, text=True)


# ---- building and reading packets -------------------------------------------------

def mac(text):
    return bytes(int(p, 16) for p in text.split(":"))


def ip6(text):
    import socket
    return socket.inet_pton(socket.AF_INET6, text)


def ip4(text):
    return bytes(int(p) for p in text.split("."))


def csum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


def v6(src, dst, proto, payload, hop=64):
    return struct.pack("!IHBB", 6 << 28, len(payload), proto, hop) + ip6(src) + ip6(dst) + payload


def l4sum6(src, dst, proto, segment):
    return csum(ip6(src) + ip6(dst) + struct.pack("!IHBB", len(segment), 0, 0, proto) + segment)


def udp6(src, dst, sport, dport, data=b"lignite"):
    seg = struct.pack("!HHHH", sport, dport, 8 + len(data), 0) + data
    seg = seg[:6] + struct.pack("!H", l4sum6(src, dst, 17, seg)) + seg[8:]
    return v6(src, dst, 17, seg)


def tcp6(src, dst, sport, dport, flags, seq=1000, ack=0):
    seg = struct.pack("!HHIIBBHHH", sport, dport, seq, ack, 5 << 4, flags, 64240, 0, 0)
    seg = seg[:16] + struct.pack("!H", l4sum6(src, dst, 6, seg)) + seg[18:]
    return v6(src, dst, 6, seg)


def ping6(src, dst):
    seg = struct.pack("!BBHHH", 128, 0, 0, 7, 1) + b"lignite"
    seg = seg[:2] + struct.pack("!H", l4sum6(src, dst, 58, seg)) + seg[4:]
    return v6(src, dst, 58, seg)


def neighbour_solicit(src, target, src_mac):
    seg = struct.pack("!BBHI", 135, 0, 0, 0) + ip6(target) + b"\x01\x01" + mac(src_mac)
    seg = seg[:2] + struct.pack("!H", l4sum6(src, target, 58, seg)) + seg[4:]
    return v6(src, target, 58, seg, hop=255)


def udp4(src, dst, sport, dport, data=b"lignite"):
    seg = struct.pack("!HHHH", sport, dport, 8 + len(data), 0) + data
    head = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(seg), 1, 0, 64, 17, 0) + ip4(src) + ip4(dst)
    head = head[:10] + struct.pack("!H", csum(head)) + head[12:]
    return head + seg


def addr6(raw):
    import socket
    return socket.inet_ntop(socket.AF_INET6, raw)


def read(frame):
    """A dict describing an IPv6 or IPv4 frame, enough to match on; None for anything else."""
    kind = frame[12:14]
    if kind == b"\x86\xdd" and len(frame) >= 54:
        p = frame[14:]
        out = {"v": 6, "src": addr6(p[8:24]), "dst": addr6(p[24:40]), "proto": p[6]}
        body = p[40:]
    elif kind == b"\x08\x00" and len(frame) >= 34:
        p = frame[14:]
        out = {"v": 4, "src": ".".join(map(str, p[12:16])), "dst": ".".join(map(str, p[16:20])), "proto": p[9]}
        body = p[(p[0] & 15) * 4:]
    else:
        return None
    if out["proto"] in (6, 17) and len(body) >= 4:
        out["sport"], out["dport"] = struct.unpack("!HH", body[:4])
        if out["proto"] == 6 and len(body) >= 14:
            out["flags"] = body[13]
    elif out["proto"] in (58, 1) and len(body) >= 2:
        out["type"], out["code"] = body[0], body[1]
    return out


class Port:
    """One end of a virtual Ethernet port; the kernel holds the other."""

    def __init__(self, name):
        self.name = name
        self.fd = os.open("/dev/net/tun", os.O_RDWR)
        fcntl.ioctl(self.fd, 0x400454CA, struct.pack("16sH", name.encode(), 0x0002 | 0x1000))  # TUNSETIFF, IFF_TAP | IFF_NO_PI
        self.frames = []
        self.lock = threading.Lock()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        while True:
            frame = os.read(self.fd, 4096)
            with self.lock:
                self.frames.append(frame)

    def kernel_mac(self):
        # Asked of the kernel in this namespace; /sys still shows the host's ports.
        if not getattr(self, "_mac", None):
            self._mac = json.loads(sh("ip", "-json", "link", "show", "dev", self.name))[0]["address"]
        return self._mac

    def send(self, packet, from_mac, ethertype=b"\x86\xdd"):
        os.write(self.fd, mac(self.kernel_mac()) + mac(from_mac) + ethertype + packet)

    def take(self):
        with self.lock:
            frames, self.frames = self.frames, []
        return [r for r in map(read, frames) if r]


PORTS = {}


def settle():
    time.sleep(0.35)


def clear():
    settle()
    for p in PORTS.values():
        p.take()


def crossed(out_port, **want):
    """Whether a packet matching `want` left the router on `out_port` since the last clear."""
    settle()
    seen = {name: port.take() for name, port in PORTS.items()}
    return any(all(f.get(k) == v for k, v in want.items()) for f in seen[out_port]), seen


def load_ruleset():
    done = lignite("--dry-run", "apply", "--yes")
    if done.returncode != 0:
        raise SystemExit(f"lignite apply failed: {done.stdout}{done.stderr}")
    sh("nft", "-f", os.path.join(ROOT, "etc/nftables.conf"))
    sh("conntrack", "-F") if subprocess.run(["sh", "-c", "command -v conntrack"], capture_output=True).returncode == 0 else None


def configure(change):
    path = os.path.join(ROOT, "etc/lignite/config.json")
    cfg = json.load(open(path))
    change(cfg)
    json.dump(cfg, open(path, "w"))
    done = lignite("check")
    if done.returncode != 0:
        raise SystemExit(f"the test configuration is not valid: {done.stdout}{done.stderr}")
    return done.stdout + done.stderr


def main():
    sh("ip", "link", "set", "lo", "up")
    for name in ("wan0", "lan0", "lab0", "guest0", "wifi0"):
        PORTS[name] = Port(name)
    open("/proc/sys/net/ipv6/conf/all/forwarding", "w").write("1")
    open("/proc/sys/net/ipv4/ip_forward", "w").write("1")
    for name, a6, a4 in (("wan0", ROUTER_WAN6, ROUTER_WAN4), ("lan0", ROUTER_LAN6, ROUTER_LAN4), ("lab0", ROUTER_LAB6, "192.168.60.1"), ("guest0", ROUTER_GUEST6, "192.168.70.1")):
        sh("ip", "link", "set", name, "up")
        sh("ip", "-6", "addr", "add", f"{a6}/64", "dev", name, "nodad")
        sh("ip", "addr", "add", f"{a4}/24", "dev", name)
    # The machines on each port are known to the router, so no test depends on
    # neighbour discovery timing.
    for dev, addr, who in (("wan0", UPSTREAM6, "upstream"), ("lan0", LAN_DEV6, "lan"), ("lab0", LAB_DEV6, "lab"), ("guest0", GUEST_DEV6, "guest")):
        sh("ip", "-6", "neigh", "add", addr, "lladdr", MAC[who], "dev", dev, "nud", "permanent")
    sh("ip", "neigh", "add", UPSTREAM4, "lladdr", MAC["upstream"], "dev", "wan0", "nud", "permanent")
    sh("ip", "neigh", "add", LAN_DEV4, "lladdr", MAC["lan"], "dev", "lan0", "nud", "permanent")
    # The port Lignite is not given: up, with an address, and a machine on it.
    sh("ip", "link", "set", "wifi0", "up")
    sh("ip", "-6", "addr", "add", f"{ROUTER_WIFI6}/64", "dev", "wifi0", "nodad")
    sh("ip", "-6", "neigh", "add", WIFI_DEV6, "lladdr", MAC["wifi"], "dev", "wifi0", "nud", "permanent")
    sh("ip", "-6", "route", "add", "default", "via", UPSTREAM6, "dev", "wan0")
    sh("ip", "route", "add", "default", "via", UPSTREAM4, "dev", "wan0")

    done = lignite("--dry-run", "init", "--wan", "wan0", "--lan", "lan0", "--lan-address", f"{ROUTER_LAN4}/24")
    if done.returncode != 0:
        raise SystemExit(f"lignite init failed: {done.stderr}")

    def base(cfg):
        lan = next(n for n in cfg["networks"] if n["name"] == "LAN")
        for name, port, third, takes in (("Lab", "lab0", 60, False), ("Guest", "guest0", 70, True)):
            cfg["networks"].append({**lan, "name": name, "interface": port, "address": f"192.168.{third}.1/24", "dhcp": None, "management": False, "ipv6": takes})
        for name in ("Lab", "Guest"):
            cfg["rules"].append({**cfg["rules"][0], "id": f"{name.lower()}-internet", "name": f"{name} internet access", "source": name})
        cfg["portal"]["enabled"] = True
        cfg["portal"]["networks"] = ["Guest"]
        cfg["ipv6"] = {"enabled": True}

    warnings = configure(base)
    load_ruleset()
    wan, lan, lab, guest = PORTS["wan0"], PORTS["lan0"], PORTS["lab0"], PORTS["guest0"]
    clear()

    print("== a device on a network with IPv6 reaches the internet")
    lan.send(udp6(LAN_DEV6, INTERNET6, 40000, 53), MAC["lan"])
    out, seen = crossed("wan0", v=6, src=LAN_DEV6, dst=INTERNET6, dport=53)
    check("its packet goes out upstream, with its own address (no address translation)", out, str(seen))
    wan.send(udp6(INTERNET6, LAN_DEV6, 53, 40000), MAC["upstream"])
    out, seen = crossed("lan0", v=6, src=INTERNET6, dst=LAN_DEV6, dport=40000)
    check("the answer comes back to it", out, str(seen))
    lan.send(tcp6(LAN_DEV6, INTERNET6, 40001, 443, 0x02), MAC["lan"])
    out, seen = crossed("wan0", v=6, src=LAN_DEV6, dport=443, flags=0x02)
    check("it can open a TCP connection outwards", out, str(seen))
    wan.send(tcp6(INTERNET6, LAN_DEV6, 443, 40001, 0x12, seq=5000, ack=1001), MAC["upstream"])
    out, seen = crossed("lan0", v=6, src=INTERNET6, dst=LAN_DEV6, sport=443)
    check("and the other side's reply reaches it", out, str(seen))

    print("== nothing on the internet can start a conversation with it")
    for label, packet, match in (
        ("a TCP connection to it is not let in", tcp6(INTERNET6, LAN_DEV6, 50000, 22, 0x02), dict(dport=22)),
        ("nor to its web port", tcp6(INTERNET6, LAN_DEV6, 50001, 443, 0x02), dict(dport=443, sport=50001)),
        ("a UDP packet to it is not let in", udp6(INTERNET6, LAN_DEV6, 50002, 5353), dict(dport=5353)),
        ("a ping to it is not let in", ping6(INTERNET6, LAN_DEV6), dict(proto=58, type=128)),
        ("a reply nobody asked for is not let in", udp6(INTERNET6, LAN_DEV6, 53, 41234), dict(dport=41234)),
        ("nor a TCP reply to a connection that never existed", tcp6(INTERNET6, LAN_DEV6, 443, 41235, 0x12), dict(dport=41235)),
    ):
        wan.send(packet, MAC["upstream"])
        out, seen = crossed("lan0", v=6, dst=LAN_DEV6, **match)
        check(label, not out, str(seen["lan0"]))

    print("== networks that do not take part in IPv6")
    lab.send(udp6(LAB_DEV6, INTERNET6, 40010, 53), MAC["lab"])
    out, seen = crossed("wan0", v=6, src=LAB_DEV6)
    check("IPv6 from an opted-out network does not leave, even from a device that gave itself an address", not out, str(seen["wan0"]))
    wan.send(udp6(INTERNET6, LAB_DEV6, 53, 40010), MAC["upstream"])
    out, seen = crossed("lab0", v=6, dst=LAB_DEV6)
    check("and nothing is routed to it", not out, str(seen["lab0"]))
    lan.send(udp6(LAN_DEV6, LAB_DEV6, 40011, 53), MAC["lan"])
    out, seen = crossed("lab0", v=6, dst=LAB_DEV6)
    check("not from another local network either", not out, str(seen["lab0"]))
    guest.send(udp6(GUEST_DEV6, INTERNET6, 40012, 53), MAC["guest"])
    out, seen = crossed("wan0", v=6, src=GUEST_DEV6)
    check("IPv6 from the guest-portal network does not leave", not out, str(seen["wan0"]))
    guest.send(udp6(GUEST_DEV6, ROUTER_GUEST6, 40013, 53), MAC["guest"])
    out, seen = crossed("guest0", v=6, src=ROUTER_GUEST6)
    check("and the router's DNS does not answer guests over IPv6, which would get around the portal", not out, str(seen["guest0"]))

    print("== the router itself, from the internet")
    for label, packet in (
        ("the console port is closed", tcp6(INTERNET6, ROUTER_WAN6, 50010, 8443, 0x02)),
        ("SSH is closed", tcp6(INTERNET6, ROUTER_WAN6, 50011, 22, 0x02)),
        ("DNS is closed", udp6(INTERNET6, ROUTER_WAN6, 50012, 53)),
        ("it does not answer ping (as configured for the upstream side)", ping6(INTERNET6, ROUTER_WAN6)),
    ):
        wan.send(packet, MAC["upstream"])
        out, seen = crossed("wan0", v=6, src=ROUTER_WAN6, dst=INTERNET6)
        check(label, not out, str(seen["wan0"]))
    wan.send(neighbour_solicit(UPSTREAM6, ROUTER_WAN6, MAC["upstream"]), MAC["upstream"])
    out, seen = crossed("wan0", v=6, src=ROUTER_WAN6, proto=58, type=136)
    check("but it still answers neighbour discovery, without which IPv6 does not work", out, str(seen["wan0"]))

    print("== the router itself, from a local network")
    lan.send(udp6(LAN_DEV6, ROUTER_LAN6, 40020, 53), MAC["lan"])
    out, seen = crossed("lan0", v=6, src=ROUTER_LAN6, dst=LAN_DEV6, proto=58, type=1)
    check("DNS over IPv6 is let through to the router (nothing listens in this test, so the kernel says so)", out, str(seen["lan0"]))
    lan.send(udp6(LAN_DEV6, ROUTER_LAN6, 40021, 9999), MAC["lan"])
    out, seen = crossed("lan0", v=6, src=ROUTER_LAN6, dst=LAN_DEV6)
    check("a port the router does not offer is silently dropped", not out, str(seen["lan0"]))
    lan.send(ping6(LAN_DEV6, ROUTER_LAN6), MAC["lan"])
    out, seen = crossed("lan0", v=6, src=ROUTER_LAN6, proto=58, type=129)
    check("it answers ping from the local network", out, str(seen["lan0"]))

    print("== IPv4 is unchanged")
    lan.send(udp4(LAN_DEV4, INTERNET4, 40030, 53), MAC["lan"], ethertype=b"\x08\x00")
    out, seen = crossed("wan0", v=4, src=ROUTER_WAN4, dst=INTERNET4, dport=53)
    check("IPv4 still leaves behind the router's own address", out, str(seen["wan0"]))

    print("== what a rule from the internet means with IPv6")
    check("the configuration check stays quiet when no rule opens the way in", "lets the internet open connections" not in warnings, warnings)

    def open_web(cfg):
        cfg["rules"].append({**cfg["rules"][0], "id": "web-in", "name": "Web from outside", "source": "WAN", "destination": "LAN", "protocol": "TCP", "port": "443"})

    warnings = configure(open_web)
    check("a rule allowing the internet into a local network is called out by the configuration check", "lets the internet open connections to devices on LAN" in warnings, warnings)
    load_ruleset()
    clear()
    wan.send(tcp6(INTERNET6, LAN_DEV6, 50020, 443, 0x02), MAC["upstream"])
    out, seen = crossed("lan0", v=6, dst=LAN_DEV6, dport=443)
    check("and it does what the warning says: that port is now reachable on every device there", out, str(seen["lan0"]))
    wan.send(tcp6(INTERNET6, LAN_DEV6, 50021, 22, 0x02), MAC["upstream"])
    out, seen = crossed("lan0", v=6, dst=LAN_DEV6, dport=22)
    check("while other ports stay closed", not out, str(seen["lan0"]))

    print("== a port that is none of the networks, and letting it in to manage the router")
    wifi = PORTS["wifi0"]

    def knock(port, sport):
        """Whether the router itself answers a connection attempt to one of its ports (nothing listens, so an answer is a refusal)."""
        clear()
        wifi.send(tcp6(WIFI_DEV6, ROUTER_WIFI6, sport, port, 0x02), MAC["wifi"])
        return crossed("wifi0", v=6, src=ROUTER_WIFI6, dst=WIFI_DEV6, sport=port)

    def pinged():
        clear()
        wifi.send(ping6(WIFI_DEV6, ROUTER_WIFI6), MAC["wifi"])
        return crossed("wifi0", v=6, src=ROUTER_WIFI6, dst=WIFI_DEV6, type=129)

    answered, seen = knock(22, 51000)
    check("left alone, SSH through it gets no answer at all", not answered, str(seen["wifi0"]))
    answered, seen = pinged()
    check("nor does a ping", not answered, str(seen["wifi0"]))

    def let_in(cfg):
        cfg["system"]["managementInterfaces"] = ["wifi0"]

    warnings = configure(let_in)
    check("listing it is accepted, and the configuration check says what that means", "can be reached through wifi0, which is not one of the networks here" in warnings, warnings)
    load_ruleset()
    answered, seen = knock(22, 51001)
    check("listed, a connection to the SSH port reaches the router", answered, str(seen["wifi0"]))
    answered, seen = knock(8443, 51002)
    check("and so does one to the console's port", answered, str(seen["wifi0"]))
    answered, seen = pinged()
    check("and a ping is answered", answered, str(seen["wifi0"]))
    answered, seen = knock(445, 51003)
    check("the router's other services stay closed to it", not answered, str(seen["wifi0"]))
    clear()
    wifi.send(udp6(WIFI_DEV6, ROUTER_WIFI6, 51004, 53), MAC["wifi"])
    answered, seen = crossed("wifi0", v=6, src=ROUTER_WIFI6, dst=WIFI_DEV6)
    check("its DNS among them", not answered, str(seen["wifi0"]))
    clear()
    wifi.send(tcp6(WIFI_DEV6, INTERNET6, 51005, 443, 0x02), MAC["wifi"])
    out, seen = crossed("wan0", v=6, src=WIFI_DEV6)
    check("nothing is routed for it to the internet", not out, str(seen["wan0"]))
    wifi.send(tcp6(WIFI_DEV6, LAN_DEV6, 51006, 22, 0x02), MAC["wifi"])
    out, seen = crossed("lan0", v=6, dst=LAN_DEV6)
    check("or to the local networks", not out, str(seen["lan0"]))

    def shut(cfg):
        cfg["system"].pop("managementInterfaces")

    configure(shut)
    load_ruleset()
    answered, seen = knock(22, 51007)
    check("taken off the list, it is closed again", not answered, str(seen["wifi0"]))

    print("== a second upstream network, and which one carries the traffic")
    wifi_gateway4, router_wifi4 = "198.18.0.1", "198.18.0.2"
    sh("ip", "addr", "add", f"{router_wifi4}/24", "dev", "wifi0")
    sh("ip", "neigh", "add", wifi_gateway4, "lladdr", MAC["wifi"], "dev", "wifi0", "nud", "permanent")

    def second(cfg):
        first = next(n for n in cfg["networks"] if n["name"] == "WAN")
        first["metric"] = 100
        cfg["networks"].append({**first, "name": "WIFI", "interface": "wifi0", "metric": 600})

    warnings = configure(second)
    check("the configuration check says which one goes first, and what it does not do yet", "WAN carries the traffic; WIFI takes over only when the link before it goes down" in warnings and "does not yet test whether the internet can be reached" in warnings, warnings)
    check("and that no rule lets anything out through the new one", "No rule allows anything out through WIFI" in warnings, warnings)
    load_ruleset()

    def metric(port):
        """The metric Lignite wrote for the routes systemd-networkd learns on a port."""
        text = open(os.path.join(ROOT, f"etc/systemd/network/10-lignite-{port}.network")).read()
        return next(line.split("=")[1] for line in text.splitlines() if line.startswith("RouteMetric="))

    # The routes systemd-networkd would install from those two files.
    check("each upstream network's file carries its metric", (metric("wan0"), metric("wifi0")) == ("100", "600"), f"{metric('wan0')} {metric('wifi0')}")
    sh("ip", "route", "del", "default")
    sh("ip", "route", "add", "default", "via", UPSTREAM4, "dev", "wan0", "metric", metric("wan0"))
    sh("ip", "route", "add", "default", "via", wifi_gateway4, "dev", "wifi0", "metric", metric("wifi0"))
    # The kernel settings Lignite wrote about where a packet may come from, loaded as apply loads them.
    rp = os.path.join(WORK, "rp.conf")
    open(rp, "w").write("".join(line + "\n" for line in open(os.path.join(ROOT, "etc/sysctl.d/90-lignite.conf")).read().splitlines() if "rp_filter" in line))
    # Every port starts strict here, whatever this machine's own defaults gave it.
    for port in ("wan0", "wifi0", "lan0"):
        open(f"/proc/sys/net/ipv4/conf/{port}/rp_filter", "w").write("1")
    sh("sysctl", "-e", "-q", "-p", rp)
    check("the check of where a packet came from is loosened on both upstream ports and on no local one", [open(f"/proc/sys/net/ipv4/conf/{port}/rp_filter").read().strip() for port in ("wan0", "wifi0", "lan0")] == ["2", "2", "1"])

    def out4(sport):
        """Which port a new connection from the local network to the internet leaves by, and as whom."""
        clear()
        lan.send(udp4(LAN_DEV4, INTERNET4, sport, 53), MAC["lan"], ethertype=b"\x08\x00")
        settle()
        seen = {name: port.take() for name, port in PORTS.items()}
        return [(name, f["src"]) for name in ("wan0", "wifi0") for f in seen[name] if f.get("v") == 4 and f.get("dst") == INTERNET4 and f.get("dport") == 53]

    check("with both up, the one with the lower metric carries the traffic, behind its own address", out4(42001) == [("wan0", ROUTER_WAN4)], str(out4(42002)))
    # The first upstream's link goes down: systemd-networkd takes its route away.
    sh("ip", "route", "del", "default", "via", UPSTREAM4, "dev", "wan0")
    check("when it goes, nothing leaves through the other until a rule names that one", out4(42003) == [], str(out4(42004)))

    def let_out(cfg):
        cfg["rules"].append({**cfg["rules"][0], "id": "lan-wifi", "name": "LAN internet access (WIFI)", "source": "LAN", "destination": "WIFI"})

    warnings = configure(let_out)
    check("with such a rule the configuration check has nothing more to say about it", "No rule allows anything out through WIFI" not in warnings, warnings)
    load_ruleset()
    check("and the traffic takes the second upstream, behind that one's address", out4(42005) == [("wifi0", router_wifi4)], str(out4(42006)))
    # The link comes back, and its route with it.
    sh("ip", "route", "add", "default", "via", UPSTREAM4, "dev", "wan0", "metric", metric("wan0"))
    check("when the first comes back, new connections go through it again", out4(42007) == [("wan0", ROUTER_WAN4)], str(out4(42008)))

    def one_again(cfg):
        cfg["networks"] = [n for n in cfg["networks"] if n["name"] != "WIFI"]
        cfg["rules"] = [r for r in cfg["rules"] if r["id"] != "lan-wifi"]
        next(n for n in cfg["networks"] if n["name"] == "WAN").pop("metric")

    configure(one_again)
    load_ruleset()
    sh("ip", "route", "del", "default", "dev", "wifi0")
    sh("ip", "route", "replace", "default", "via", UPSTREAM4, "dev", "wan0")
    sh("ip", "addr", "del", f"{router_wifi4}/24", "dev", "wifi0")

    print("== IPv6 switched off")

    def off(cfg):
        cfg["ipv6"] = {"enabled": False}
        cfg["rules"] = [r for r in cfg["rules"] if r["id"] != "web-in"]

    configure(off)
    load_ruleset()
    clear()
    lan.send(udp6(LAN_DEV6, INTERNET6, 40040, 53), MAC["lan"])
    out, seen = crossed("wan0", v=6, src=LAN_DEV6)
    check("the firewall routes no IPv6 at all, even with the kernel willing to", not out, str(seen["wan0"]))
    wan.send(tcp6(INTERNET6, LAN_DEV6, 50030, 443, 0x02), MAC["upstream"])
    out, seen = crossed("lan0", v=6, dst=LAN_DEV6)
    check("in either direction", not out, str(seen["lan0"]))
    lan.send(udp4(LAN_DEV4, INTERNET4, 40041, 53), MAC["lan"], ethertype=b"\x08\x00")
    out, seen = crossed("wan0", v=4, src=ROUTER_WAN4, dst=INTERNET4)
    check("IPv4 carries on as before", out, str(seen["wan0"]))

    print("== what the list of services says of the firewall")

    # The firewall's unit only loads the rules and ends; on Arch it then counts
    # as stopped. What the list says has to come from the kernel, not from it.
    def firewall():
        done = lignite("services")
        line = next((l for l in done.stdout.splitlines() if l.startswith("Firewall")), "")
        return line.split()[1] if len(line.split()) > 1 else f"nothing: {done.stdout}{done.stderr}"

    check("with the rules loaded, the firewall is listed as running", firewall() == "running", firewall())
    sh("nft", "delete", "table", "inet", "lignite")
    check("and not as running once they are gone", firewall() in ("stopped", "failed", "missing"), firewall())
    load_ruleset()
    check("and as running again when they are back", firewall() == "running", firewall())

    print()
    print("ipv6 sandbox: all checks passed" if not failed else "ipv6 sandbox: FAILURES above")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
