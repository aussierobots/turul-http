#!/usr/bin/env python3
"""The server the host adapter tests call: /echo, /events, /forever, /slow and /left (how many readers of a stream have
gone). It allows every origin, so that a page served from elsewhere may call it. Usage: host-test-server.py PORT"""

import socketserver, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

left = 0

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def cors(self):
        self.send_header("access-control-allow-origin", "*")
        self.send_header("access-control-allow-headers", "content-type, x-ask")
        self.send_header("access-control-expose-headers", "x-answer")

    def answer(self, body, extra=()):
        self.send_response(200)
        self.cors()
        for name, value in extra:
            self.send_header(name, value)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_OPTIONS(self):
        self.send_response(204)
        self.cors()
        self.send_header("content-length", "0")
        self.end_headers()

    def body(self):
        if self.headers.get("transfer-encoding", "").lower() != "chunked":
            return self.rfile.read(int(self.headers.get("content-length", 0)))
        body = b""
        while size := int(self.rfile.readline(), 16):
            body += self.rfile.read(size)
            self.rfile.readline()
        self.rfile.readline()
        return body

    def do_POST(self):
        body = self.body()
        self.answer(body, [("x-answer", self.headers.get("x-ask", "none"))])

    def do_GET(self):
        global left
        if self.path == "/left":
            return self.answer(str(left).encode())
        if self.path == "/slow":
            time.sleep(5)
            return self.answer(b"late")
        self.send_response(200)
        self.cors()
        self.send_header("content-type", "text/event-stream")
        self.send_header("transfer-encoding", "chunked")
        self.end_headers()
        count = 10**9 if self.path == "/forever" else 5
        try:
            for number in range(count):
                data = f"data: {number}\n\n".encode()
                self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
                self.wfile.flush()
                time.sleep(0.2)
            self.wfile.write(b"0\r\n\r\n")
        except (BrokenPipeError, ConnectionResetError):
            left += 1
            self.close_connection = True

class Server(ThreadingHTTPServer):
    # HTTPServer looks its own name up before it listens, which can take longer than a test waits.
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)


server = Server(("127.0.0.1", int(sys.argv[1])), Handler)
print("listening", flush=True)
server.serve_forever()
