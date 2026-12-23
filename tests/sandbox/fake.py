"""Stand-ins for Tor, dnsmasq and "the internet" used by tor.sh.

  fake.py tor <torrc> <dnsmasq-address>...   listen exactly where the generated torrc says
  fake.py internet                           answer on any address (run in the "internet" namespace)
  fake.py lanhost <address>                  a web server on a local network
"""
import re, socket, sys, threading

def tcp(addr, port, reply):
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind((addr, port)); s.listen(32)
    def loop():
        while True:
            c, _ = s.accept()
            try: c.sendall(reply)
            finally: c.close()
    threading.Thread(target=loop, daemon=True).start()

def udp(addr, port, reply):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind((addr, port))
    def loop():
        while True:
            _, peer = s.recvfrom(2048); s.sendto(reply, peer)
    threading.Thread(target=loop, daemon=True).start()

role = sys.argv[1]
if role == "tor":
    for line in open(sys.argv[2]):
        m = re.match(r"(TransPort|DNSPort) ([\d.]+):(\d+)", line)
        if m and m[1] == "TransPort": tcp(m[2], int(m[3]), b"TOR")
        if m and m[1] == "DNSPort": udp(m[2], int(m[3]), b"TORDNS")
    for addr in sys.argv[3:]:
        udp(addr, 53, b"DNSMASQ")
elif role == "internet":
    for port in (80, 443): tcp("0.0.0.0", port, b"INTERNET")
    for port in (53, 123, 4000): udp("0.0.0.0", port, b"INTERNET")
elif role == "lanhost":
    tcp(sys.argv[2], 80, b"LOCAL")
threading.Event().wait()
