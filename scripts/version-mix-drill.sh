#!/usr/bin/env bash
# I8: does the load test actually split a run across two mirror versions?
#
# The honest way to answer is to cause it: a stub server that flips
# X-Kindred-Mirror-Version every few responses, then run the real load test against it and
# check that the report names both versions with counts. Swapping the real mirror instead
# costs a measured 683 s reload (mirror_reload.last_ms) and would test the reload path, not
# the reporting path.
#
# The stub serves only what the load test asks for: any path, 200, a body, and a header that
# alternates. It is a drill, not a fake server for the site.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PORT="${PORT:-8161}"
TMP="$(mktemp -d)"
trap 'kill "${STUB:-0}" 2>/dev/null || true; rm -rf "$TMP"' EXIT

cat > "$TMP/stub.py" <<'PY'
import http.server, itertools, sys

versions = itertools.cycle(["vA", "vA", "vB"])
hits = {"n": 0}

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        hits["n"] += 1
        body = b"<html><body>stub</body></html>"
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("X-Kindred-Mirror-Version", next(versions))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass

http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY

python3 "$TMP/stub.py" "$PORT" &
STUB=$!

for _ in $(seq 1 40); do
  curl -s -o /dev/null --max-time 2 "http://127.0.0.1:$PORT/" && break
  sleep 0.25
done

# 8 requests: enough for both versions to appear, small enough to be a drill.
out=$(python3 "$HERE/load-test.py" "http://127.0.0.1:$PORT" 8 1 2>&1)
rc=$?

va=$(printf '%s' "$out" | grep -o 'mirror: vA answered [0-9]*' | grep -o '[0-9]*$')
vb=$(printf '%s' "$out" | grep -o 'mirror: vB answered [0-9]*' | grep -o '[0-9]*$')

fail() { echo "FAIL: $1"; printf '%s\n' "$out" | tail -6; exit 1; }

[ -n "${va:-}" ] || fail "the report never named vA"
[ -n "${vb:-}" ] || fail "the report never named vB — a mixed run was not split"
printf '%s' "$out" | grep -q 'the mirror MOVED during this run' || fail "no movement note"
printf '%s' "$out" | grep -q 'LOAD PASS' || fail "a header mix is not a load failure, but the run failed"
[ "$rc" -eq 0 ] || fail "load test exited $rc"

echo "mix drill ok: vA=$va vB=$vb, movement reported, LOAD PASS, exit 0"
