#!/usr/bin/env python3
"""The history of connections, against the kernel's own connection tracking. Run by traffic.sh."""
import gzip
import json
import os
import secrets
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

LIGNITE, WORK = sys.argv[1], sys.argv[2]
ROOT = os.path.join(WORK, "root")
PORT = 18497
API = f"http://127.0.0.1:{PORT}"
CLIENT, ROUTER_LAN, ROUTER_WAN, SERVER = "192.168.10.30", "192.168.10.1", "203.0.113.1", "203.0.113.9"
failed = 0


def check(label, ok, detail=""):
    global failed
    print(f"    {'ok  ' if ok else 'FAIL'}  {label}")
    if not ok:
        failed += 1
        if detail:
            print("            " + str(detail).strip().replace("\n", "\n            ")[:1500])


def sh(*args, ok=True):
    done = subprocess.run(args, capture_output=True, text=True)
    if ok and done.returncode != 0:
        raise SystemExit(f"{' '.join(args)}: {done.stderr.strip() or done.stdout.strip()}")
    return done.stdout


def wait_for(seconds, probe, every=0.5):
    until = time.time() + seconds
    while time.time() < until:
        found = probe()
        if found:
            return found
        time.sleep(every)
    return None


class Space:
    """A network namespace of its own, held open by a sleeping process."""

    def __init__(self):
        self.holder = subprocess.Popen(["unshare", "-n", "sleep", "900"])
        time.sleep(0.3)
        self.pid = str(self.holder.pid)
        self.started = []

    def run(self, *args, ok=True):
        return sh("nsenter", "-t", self.pid, "-n", *args, ok=ok)

    def start(self, *args):
        child = subprocess.Popen(["nsenter", "-t", self.pid, "-n", *args], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.started.append(child)
        return child

    def close(self):
        for child in self.started + [self.holder]:
            child.kill()


class Console:
    """A signed-in session with the management API."""

    def __init__(self):
        self.cookie = None

    def call(self, path, body=None):
        request = urllib.request.Request(API + path, data=None if body is None else json.dumps(body).encode(), method="GET" if body is None else "POST")
        if body is not None:
            request.add_header("Content-Type", "application/json")
            request.add_header("X-Lignite", "1")
        if self.cookie:
            request.add_header("Cookie", self.cookie)
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                if response.headers.get("Set-Cookie"):
                    self.cookie = response.headers["Set-Cookie"].split(";")[0]
                return response.status, json.loads(response.read() or b"{}")
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"{}")

    def traffic(self, since, **filters):
        query = "&".join([f"from={int(since)}", "limit=50"] + [f"{k}={v}" for k, v in filters.items()])
        status, body = self.call(f"/api/traffic?{query}")
        return body if status == 200 else {"flows": [], "error": body}


def settings(change):
    path = os.path.join(ROOT, "etc/lignite/config.json")
    cfg = json.load(open(path))
    change(cfg)
    json.dump(cfg, open(path, "w"))


def main():
    client, server = Space(), Space()
    try:
        return run(client, server)
    finally:
        client.close()
        server.close()


def run(client, server):
    print("== a router with a machine behind it and a server in front of it")
    sh("ip", "link", "set", "lo", "up")
    sh("ip", "link", "add", "lan0", "type", "veth", "peer", "name", "eth0", "netns", client.pid)
    sh("ip", "link", "add", "wan0", "type", "veth", "peer", "name", "eth0", "netns", server.pid)
    sh("ip", "addr", "add", f"{ROUTER_LAN}/24", "dev", "lan0")
    sh("ip", "addr", "add", f"{ROUTER_WAN}/24", "dev", "wan0")
    sh("ip", "link", "set", "lan0", "up")
    sh("ip", "link", "set", "wan0", "up")
    for space, address, gateway in ((client, CLIENT, ROUTER_LAN), (server, SERVER, None)):
        space.run("ip", "link", "set", "lo", "up")
        space.run("ip", "addr", "add", f"{address}/24", "dev", "eth0")
        space.run("ip", "link", "set", "eth0", "up")
        if gateway:
            space.run("ip", "route", "add", "default", "via", gateway)
    open("/proc/sys/net/ipv4/ip_forward", "w").write("1")
    rules = """
table ip sandbox {
  chain prerouting {
    type nat hook prerouting priority -100;
    iifname "wan0" tcp dport 8443 dnat to %s:9000
  }
  chain postrouting {
    type nat hook postrouting priority 100;
    oifname "wan0" masquerade
  }
  chain forward {
    type filter hook forward priority 0;
    ct state established,related accept
    accept
  }
  chain input {
    type filter hook input priority 0;
    ct state established,related accept
    accept
  }
}
""" % CLIENT
    done = subprocess.run(["nft", "-f", "-"], input=rules, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit("nft: " + done.stderr)
    client_mac = json.loads(client.run("ip", "-json", "link", "show", "eth0"))[0]["address"]

    # What the server hands out, and the server itself.
    web = os.path.join(WORK, "web")
    os.makedirs(web)
    open(os.path.join(web, "blob"), "wb").write(os.urandom(60_000))
    server.start("python3", "-I", "-m", "http.server", "8080", "--bind", SERVER, "--directory", web)
    reached = wait_for(15, lambda: client.run("python3", "-I", "-c", f"import urllib.request; print(len(urllib.request.urlopen('http://{SERVER}:8080/blob', timeout=5).read()))", ok=False).strip() == "60000")
    check("the machine reaches the server through the router", bool(reached))
    sh("conntrack", "-F", ok=False)

    print("== the service, told to keep a history")
    done = subprocess.run([LIGNITE, "--root", ROOT, "init", "--wan", "wan0", "--lan", "lan0", "--lan-address", f"{ROUTER_LAN}/24"], capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"lignite init failed: {done.stderr}")
    settings(lambda cfg: cfg.update(traffic={"enabled": True, "networks": [], "days": 30, "memoryMb": 64}))
    # The tables of countries and companies, as the router would have downloaded them.
    geo = os.path.join(ROOT, "var/lib/lignite/geo")
    os.makedirs(geo)
    gzip.open(os.path.join(geo, "country.csv.gz"), "wt").write("203.0.113.0,203.0.113.255,DE\n")
    gzip.open(os.path.join(geo, "asn.csv.gz"), "wt").write('203.0.113.0,203.0.113.255,64501,"Test Hosting, GmbH"\n')
    json.dump({"month": time.strftime("%Y-%m", time.gmtime()), "updated": int(time.time()), "tried": int(time.time())}, open(os.path.join(geo, "meta.json"), "w"))
    # What the DNS server would have logged when the machine looked the server up.
    os.makedirs(os.path.join(ROOT, "var/log/lignite"))
    stamp = time.strftime("%b %d %H:%M:%S")
    open(os.path.join(ROOT, "var/log/lignite/dnsmasq.log"), "w").write(
        f"{stamp} dnsmasq[9]: 41 {CLIENT}/40000 query[A] www.test.example from {CLIENT}\n"
        f"{stamp} dnsmasq[9]: 41 {CLIENT}/40000 reply www.test.example is <CNAME>\n"
        f"{stamp} dnsmasq[9]: 41 {CLIENT}/40000 reply edge.cdn.example.net is {SERVER}\n"
    )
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
        check("the history needs a signed-in session", console.call("/api/traffic/status")[0] == 401)
        check("signing in works", console.call("/api/login", {"password": password})[0] == 200)
        status = wait_for(20, lambda: (lambda s: s if s.get("collecting") else None)(console.call("/api/traffic/status")[1])) or console.call("/api/traffic/status")[1]
        check("the firewall's reports are being read", status.get("collecting") is True and not status.get("problem"), json.dumps(status))
        check("the tables of countries and companies are loaded", status.get("geo", {}).get("loaded") is True and status["geo"].get("countries") == 1, json.dumps(status.get("geo")))
        counting = open("/proc/sys/net/netfilter/nf_conntrack_acct").read().strip() == "1"
        if not counting:
            print("    note  the kernel does not count bytes in this namespace; byte counts are not checked")
        # Let the service learn who is on the local network and read the DNS log.
        sh("ping", "-c", "1", "-W", "2", CLIENT, ok=False)
        time.sleep(12)

        print("== a connection out")
        began = time.time() - 2
        got = client.run("python3", "-I", "-c", f"import urllib.request; print(len(urllib.request.urlopen('http://{SERVER}:8080/blob', timeout=5).read()))", ok=False).strip()
        check("the machine fetched 60 000 bytes from the server", got == "60000", got)
        opened = wait_for(10, lambda: (lambda t: t if t.get("open") else None)(console.traffic(began)))
        flow = (opened or {}).get("flows", [{}])[0] if opened else {}
        check("while the kernel still holds it, it is shown as open", bool(opened) and flow.get("open") is True and flow.get("remote") == SERVER, json.dumps(console.traffic(began))[:800])
        check("with the name the machine asked for", flow.get("name") == "www.test.example" and flow.get("site") == "test.example", json.dumps(flow))
        sh("conntrack", "-F")
        ended = wait_for(10, lambda: (lambda t: t if any(not f["open"] for f in t.get("flows", [])) else None)(console.traffic(began)))
        flows = [f for f in (ended or {}).get("flows", []) if not f["open"]]
        flow = flows[0] if flows else {}
        check("once it ends it is recorded, one connection", len(flows) == 1, json.dumps(console.traffic(began))[:1500])
        check("from the local machine's side", (flow.get("dir"), flow.get("local"), flow.get("remote"), flow.get("port"), flow.get("proto"), flow.get("network")) == ("out", CLIENT, SERVER, 8080, 6, "LAN"), json.dumps(flow))
        check("under the machine's hardware address", flow.get("device") == client_mac, f"{flow.get('device')} is not {client_mac}")
        check("with the name it asked for, not the last alias", flow.get("name") == "www.test.example" and flow.get("site") == "test.example", json.dumps(flow))
        check("and the country and company of the far end", (flow.get("country"), flow.get("owner"), flow.get("ownerName")) == ("DE", 64501, "Test Hosting, GmbH"), json.dumps(flow))
        if counting:
            check("and what it moved", flow.get("bytesIn", 0) >= 60_000 and 0 < flow.get("bytesOut", 0) < 60_000, json.dumps(flow))
        summary = console.traffic(began)
        check("the lists name the country, the site, the company and the machine",
              [t["key"] for t in summary.get("countries", [])] == ["DE"] and [t["key"] for t in summary.get("sites", [])] == ["test.example"] and [(t["key"], t["label"]) for t in summary.get("owners", [])] == [("64501", "Test Hosting, GmbH")] and [t["key"] for t in summary.get("devices", [])] == [client_mac],
              json.dumps({k: summary.get(k) for k in ("countries", "sites", "owners", "devices")}))
        check("and a filter narrows them", console.traffic(began, country="DE").get("connections") == 1 and console.traffic(began, country="CN").get("connections") == 0 and console.traffic(began, site="test.ex").get("connections") == 1 and console.traffic(began, device=client_mac).get("connections") == 1 and console.traffic(began, device="192.168.10.99").get("connections") == 0)

        print("== a connection in, and one to the router itself")
        client.start("python3", "-I", "-c", f"import socket; s=socket.create_server(('{CLIENT}', 9000)); c,_=s.accept(); c.recv(64); c.sendall(b'x'*5000); c.close()")
        time.sleep(1)
        got = server.run("python3", "-I", "-c", f"import socket; c=socket.create_connection(('{ROUTER_WAN}', 8443), timeout=5); c.sendall(b'hello'); n=0\nwhile True:\n    d=c.recv(4096)\n    if not d: break\n    n+=len(d)\nprint(n)", ok=False).strip()
        check("the server reaches the machine through the port the router passes on", got == "5000", got)
        client.run("python3", "-I", "-c", f"import socket\ntry:\n    socket.create_connection(('{ROUTER_LAN}', {PORT}), timeout=2).close()\nexcept OSError:\n    pass", ok=False)
        client.run("ping", "-c", "1", "-W", "2", ROUTER_LAN, ok=False)
        time.sleep(1)
        sh("conntrack", "-F")
        inward = wait_for(10, lambda: (lambda t: t if t.get("connections") else None)(console.traffic(began, dir="in")))
        flow = (inward or {}).get("flows", [{}])[0] if inward else {}
        check("a connection let in is recorded as incoming, on the port it came to", (flow.get("dir"), flow.get("local"), flow.get("remote"), flow.get("port"), flow.get("device")) == ("in", CLIENT, SERVER, 8443, client_mac), json.dumps(console.traffic(began))[:1500])
        if counting:
            check("with the bytes the machine sent and received the right way round", flow.get("bytesOut", 0) >= 5000 and 0 < flow.get("bytesIn", 0) < 5000, json.dumps(flow))
        everything = console.traffic(began)
        check("what went to the router itself is not in the history", everything.get("connections") == 2 and all(f["remote"] == SERVER for f in everything.get("flows", [])), json.dumps(everything.get("flows"))[:1500])

        print("== on disk")
        def from_disk():
            done = subprocess.run([LIGNITE, "--root", ROOT, "traffic", "--hours", "1", "--json"], capture_output=True, text=True)
            try:
                return json.loads(done.stdout)
            except ValueError:
                return {"error": done.stderr}
        written = wait_for(30, lambda: (lambda t: t if t.get("connections") == 2 else None)(from_disk()), every=2) or from_disk()
        check("the history is written to disk and read back without the service", written.get("connections") == 2 and {f["dir"] for f in written.get("flows", [])} == {"out", "in"} and written["flows"][-1].get("name") == "www.test.example", json.dumps(written)[:1500])
        listing = subprocess.run([LIGNITE, "--root", ROOT, "traffic", "--hours", "1"], capture_output=True, text=True).stdout
        check("`lignite traffic` lists the country, the site and the company", "DE" in listing and "test.example" in listing and "Test Hosting, GmbH" in listing and "2 connections" in listing, listing)
        files = sorted(os.listdir(os.path.join(ROOT, "var/lib/lignite/traffic")))
        check("as one file of connections and one of names for the day", len(files) == 2 and files[0].startswith("flows-") and files[1].startswith("names-"), str(files))
        check("which only the administrator can read", all(os.stat(os.path.join(ROOT, "var/lib/lignite/traffic", f)).st_mode & 0o077 == 0 for f in files))
        check("clearing forgets it", console.call("/api/traffic/clear", {})[0] == 200 and console.traffic(began).get("connections") == 0 and os.listdir(os.path.join(ROOT, "var/lib/lignite/traffic")) == [] and from_disk().get("connections") == 0)

        print("== switched off")
        settings(lambda cfg: cfg["traffic"].update(enabled=False))
        stopped = wait_for(15, lambda: console.call("/api/traffic/status")[1].get("collecting") is False)
        check("the service stops reading the firewall's reports", bool(stopped), json.dumps(console.call("/api/traffic/status")[1]))
        time.sleep(1)
        check("and the program that relayed them is gone", "conntrack -E" not in sh("ps", "-eo", "args"))
        client.run("python3", "-I", "-c", f"import urllib.request; urllib.request.urlopen('http://{SERVER}:8080/blob', timeout=5).read()", ok=False)
        sh("conntrack", "-F", ok=False)
        time.sleep(3)
        check("nothing more is recorded", console.traffic(began).get("connections") == 0, json.dumps(console.traffic(began))[:800])
    finally:
        daemon.send_signal(signal.SIGTERM)
        try:
            daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            daemon.kill()
        log.close()

    print()
    print("traffic sandbox: all checks passed" if not failed else "traffic sandbox: FAILURES above")
    if failed:
        print("--- daemon log:")
        print("".join(open(os.path.join(WORK, "daemon.log")).readlines()[-25:]))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
