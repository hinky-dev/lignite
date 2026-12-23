"""probe.py tcp|udp <host> <port>: prints who answered, or how the attempt failed."""
import socket, sys
kind, host, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
try:
    if kind == "tcp":
        s = socket.create_connection((host, port), timeout=2); s.settimeout(2); print(s.recv(64).decode() or "closed")
    else:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(2); s.connect((host, port)); s.send(b"q"); print(s.recv(64).decode())
except socket.timeout: print("timeout")
except ConnectionRefusedError: print("refused")
except OSError: print("blocked")
