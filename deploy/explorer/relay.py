"""Per-request TCP relay. The destination is fixed before a worker gets the socket."""
from contextlib import contextmanager
import select
import socket
import socketserver
import threading


class Forward(socketserver.BaseRequestHandler):
    def handle(self):
        with socket.socket(self.server.family, socket.SOCK_STREAM) as peer:
            peer.settimeout(15)
            self.request.settimeout(15)
            peer.connect(self.server.endpoint)
            pair = [self.request, peer]
            while True:
                ready, _, _ = select.select(pair, [], [], 40)
                if not ready:
                    return
                for source in ready:
                    data = source.recv(65536)
                    if not data:
                        return
                    (peer if source is self.request else self.request).sendall(data)


@contextmanager
def listen(address, endpoint):
    server = socketserver.ThreadingUnixStreamServer if isinstance(address, str) else socketserver.ThreadingTCPServer
    with server(address, Forward) as relay:
        relay.daemon_threads = True
        relay.family = socket.AF_UNIX if isinstance(endpoint, str) else socket.AF_INET
        relay.endpoint = endpoint
        thread = threading.Thread(target=relay.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield relay.server_address
        finally:
            relay.shutdown()
            thread.join()
