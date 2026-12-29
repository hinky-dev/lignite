#!/usr/bin/env python3
"""Asks a DHCP server for an address, as a machine joining a network would,
for tests/sandbox/dns.sh. Says who it is the way real machines do: a vendor
class, a name, and the list of options it wants.

    dhcp_client.py <interface> <hardware address> <vendor class> <name> <options, comma separated>

Prints the address it was given. Exits 1 when no server answers.
"""
import socket
import struct
import sys

interface, mac_text, vendor, name, wanted = sys.argv[1:6]
mac = bytes(int(part, 16) for part in mac_text.split(":"))
wanted = bytes(int(n) for n in wanted.split(","))
XID = 0x4C49474E


def message(kind, extra=b""):
    # op, hardware type and length, hops, id, seconds, flags (answer by broadcast),
    # four addresses, the hardware address, two unused names, and the options marker.
    fixed = struct.pack("!BBBBIHH4s4s4s4s16s192s4s", 1, 1, 6, 0, XID, 0, 0x8000, b"", b"", b"", b"", mac, b"", b"\x63\x82\x53\x63")
    options = bytes([53, 1, kind]) + bytes([61, 7, 1]) + mac
    options += bytes([60, len(vendor)]) + vendor.encode() + bytes([12, len(name)]) + name.encode() + bytes([55, len(wanted)]) + wanted
    return fixed + options + extra + b"\xff"


def answer(sock, kind):
    """The next answer of this kind to our request: (address offered, options)."""
    while True:
        data = sock.recv(2048)
        if len(data) < 240 or data[0] != 2 or struct.unpack("!I", data[4:8])[0] != XID:
            continue
        options, at = {}, 240
        while at < len(data) and data[at] != 255:
            if data[at] == 0:
                at += 1
                continue
            options[data[at]] = data[at + 2:at + 2 + data[at + 1]]
            at += 2 + data[at + 1]
        if options.get(53) == bytes([kind]):
            return data[16:20], options


sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode())
sock.bind(("", 68))
sock.settimeout(5)
try:
    sock.sendto(message(1), ("255.255.255.255", 67))  # discover
    offered, options = answer(sock, 2)  # offer
    sock.sendto(message(3, bytes([50, 4]) + offered + bytes([54, 4]) + options[54]), ("255.255.255.255", 67))  # request
    given, _ = answer(sock, 5)  # acknowledged
except (socket.timeout, KeyError) as e:
    print(f"no address: {e!r}", file=sys.stderr)
    sys.exit(1)
print(".".join(str(b) for b in given))
