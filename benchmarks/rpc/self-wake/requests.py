"""Sends 3000 requests down one connection for each of three kinds, and names each kind once its connection is closed."""
import socket
import sys
import time
host, port = sys.argv[1].rsplit(':', 1)
for name, request in [
    ('GET, no body', b'GET /stats HTTP/1.1\r\nHost: t\r\n\r\n'),
    ('POST, body never read', b'POST /stats HTTP/1.1\r\nHost: t\r\nContent-Length: 2\r\n\r\n{}'),
    ('POST, body read', b'POST /rpc HTTP/1.1\r\nHost: t\r\nContent-Length: 2\r\n\r\n{}'),
]:
    s = socket.create_connection((host, int(port)))
    buf = b''
    for _ in range(3000):
        s.sendall(request)
        while True:
            head, sep, rest = buf.partition(b'\r\n\r\n')
            if sep:
                length = next(int(l.split(b':')[1]) for l in head.lower().split(b'\r\n') if l.startswith(b'content-length'))
                if len(rest) >= length:
                    buf = rest[length:]
                    break
            got = s.recv(65536)
            assert got, 'closed'
            buf += got
    s.close()
    print(name, flush=True)
    time.sleep(0.3)
