#!/usr/bin/env bash
# R8 drill: the HTML pages obey the same budget as the API, and say so with a header.
#
# Why a second instance. The live server's page budget is 1200/hour so that a reader can
# click through recommendations; hammering it 1201 times inside a gate would take minutes
# and would also rate-limit the gate itself. This starts a throwaway instance on a spare
# port with `KINDRED_PAGE_RATE_HOUR=3` and proves the mechanism, which is the thing that
# can regress. The production number is asserted separately (health prints both budgets).
#
# Pass/fail rule, stated before the run:
#
#   PASS if   a 404 answered while the budget was intact (a dead link is not a page read)
#         and three successes all answer 200 on a budget of 3 (so the miss was not charged)
#         and the 4th /works/{id} in the window answers 429
#         and that 429 carries a numeric Retry-After
#         and the body is HTML (this is a browser surface, not the JSON API)
#         and /recommend is limited by the SAME bucket (its 429 arrives at the same point)
set -uo pipefail

PORT="${1:-}"
if [ -z "$PORT" ]; then
  # Ask the kernel, not `ss`: the first version scanned 8060-8079 with an `ss` filter
  # that reported occupied ports as free, and the drill died on "Address already in use",
  # which says nothing about the rate limiter. Binding is the only honest test.
  PORT=$(python3 - <<'PY'
import socket
for p in range(8100, 8200):
    s = socket.socket()
    try:
        s.bind(("127.0.0.1", p))
        print(p)
        break
    except OSError:
        continue
    finally:
        s.close()
PY
)
fi
[ -n "${PORT:-}" ] || { echo "FAIL: no free port in 8100-8199"; exit 1; }

SLOW="${KINDRED_GATE_SLOW:-400}"
BIN="${KINDRED_BIN:-/usr/local/bin/kindred-rs}"
WEB_DIR="${KINDRED_WEB_DIR:-/home/alvaro/kindred-rs-web}"
CORPUS="${KINDRED_CORPUS:-/home/alvaro/kindling-data/ao3_metadata.db}"
STATE="${KINDRED_STATE_DB_LIVE:-/var/lib/kindred/kindred.db}"
CACHE="${KINDRED_CACHE:-/home/alvaro/.cache/kindred-rs/index-v1.json}"
SEARCH_DB="${KINDRED_SEARCH_DB:-/home/alvaro/.cache/kindred-rs/search.db}"

LOGDIR="$(mktemp -d /tmp/kindred-limit.XXXXXX)"
trap 'kill "${pid:-}" 2>/dev/null; rm -rf "$LOGDIR"' EXIT

KINDRED_LISTEN="127.0.0.1:$PORT" \
KINDRED_CORPUS="$CORPUS" \
KINDRED_STATE_DB="$STATE" \
KINDRED_CACHE="$CACHE" \
KINDRED_SEARCH_DB="$SEARCH_DB" \
KINDRED_WEB_DIR="$WEB_DIR" \
KINDRED_PAGE_RATE_HOUR=3 \
KINDRED_PAGE_RATE_DAY=3 \
RUST_LOG=warn \
  "$BIN" >"$LOGDIR/out.log" 2>&1 &
pid=$!

BASE="http://127.0.0.1:$PORT"
ready=""
for _ in $(seq 1 300); do
  code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 "$BASE/api/v1/health")
  [ "$code" = "200" ] && { ready=1; break; }
  sleep 2
done
if [ -z "$ready" ]; then
  echo "FAIL: the throwaway instance never answered health"
  tail -5 "$LOGDIR/out.log"
  exit 1
fi

# A work id that exists, taken from the running instance rather than hardcoded.
work=$(curl -s --max-time "$SLOW" "$BASE/api/v1/search?q=coffee&limit=1" \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["works"][0]["id"])' 2>/dev/null)
[ -n "${work:-}" ] || { echo "FAIL: could not find a work id to hammer"; exit 1; }

fail=0
say() { echo "$@"; }

# 0: one miss first, while budget remains — proves a browser hitting a dead link is not
# spending the reader's budget.
miss0=$(curl -s -o /dev/null -w '%{http_code}' --max-time "$SLOW" "$BASE/works/1")
if [ "$miss0" = "404" ]; then
  say "ok   a 404 does not spend the budget (answered 404 with the budget intact)"
else
  say "FAIL the pre-budget miss answered $miss0, expected 404"
  fail=1
fi

# The budget is 3. One request warms the pool (a cold build on a loaded host is measured
# in MINUTES, not seconds, and an un-warmed request makes every later assertion a
# measurement of the host), then the remaining two are the budget, then the next is 429.
warm=$(curl -s -o /dev/null -w '%{http_code}' --max-time 600 "$BASE/works/$work")
if [ "$warm" = "200" ]; then
  say "ok   the first work page answers 200 (cold pool build, budget 1 of 3 spent)"
else
  say "FAIL the warming work page answered $warm"
  if ! kill -0 "$pid" 2>/dev/null; then
    say "FAIL: the throwaway instance exited; its log follows"
    tail -5 "$LOGDIR/out.log" | sed 's/^/      /'
  fi
  fail=1
fi

# 400 s, not 120: the comment above says a cold build is measured in minutes, and on this host a
# work page has been measured at 58-166 s warm and slower under load. With a 120 s budget the drill
# reported "success 2 answered 000" — a render cost dressed as a dead socket — and then, because
# the limiter counts SUCCESSFUL requests only, the 4th request was still inside the budget and
# answered 200, failing the assertion the drill exists for.
for i in 2 3; do
  code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 400 "$BASE/works/$work")
  [ "$code" = "200" ] || { say "FAIL: success $i answered $code, expected 200"; fail=1; }
done

# 4: over budget. Headers and body in one request.
hdr=$(curl -s -D - -o "$LOGDIR/fourth.html" -w '\n%{http_code}' --max-time "$SLOW" "$BASE/works/$work")
code=$(printf '%s' "$hdr" | tail -1)
status_hdr=$(printf '%s' "$hdr" | tr -d '\r' | grep -i '^retry-after:' | head -1)
if [ "$code" = "429" ]; then
  say "ok   the 4th work page in the window is 429 (budget 3, all spent)"
else
  say "FAIL the 4th work page answered $code, expected 429"
  fail=1
fi
if printf '%s' "$status_hdr" | grep -qi 'retry-after: *[0-9]'; then
  say "ok   the 429 carries Retry-After (${status_hdr#*: })"
else
  say "FAIL the 429 has no numeric Retry-After: ${status_hdr:-<absent>}"
  fail=1
fi
if grep -qi '<html' "$LOGDIR/fourth.html"; then
  say "ok   the 429 body is HTML, not JSON"
else
  say "FAIL the 429 body is not HTML"
  fail=1
fi

# /recommend shares the bucket: still limited, now that the budget is spent.
rcode=$(curl -s -o /dev/null -w '%{http_code}' --max-time "$SLOW" "$BASE/recommend?seed=$work")
if [ "$rcode" = "429" ]; then
  say "ok   /recommend shares the same budget (429 with the work page's budget spent)"
else
  say "FAIL /recommend answered $rcode while the page budget was spent"
  fail=1
fi

# Deliberately NOT asserted: that a 404 answers 404 after the budget is spent. It does
# not — the budget is checked before the lookup, because doing the lookup first is the
# expensive thing the budget exists to prevent. The first assertion already proves a miss
# is not charged: with a budget of 3, a charged miss would make the third success a 429.

if [ "$fail" -eq 0 ]; then echo "limit drill ok"; exit 0; fi
echo "limit drill FAILED"
exit 1
