import http.server, sys, os
OUT = sys.argv[2]
class H(http.server.SimpleHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        open(OUT, 'wb').write(body); self.send_response(204); self.end_headers()
    def log_message(self, *a): pass
os.chdir(sys.argv[3])
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), H).serve_forever()
