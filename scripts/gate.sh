#!/usr/bin/env bash
# The deploy gate. Names the deployed instance's own behaviour; refuses to call
# an unreachable server a drifted one (exit 2 = SKIPPED, not FAIL).
set -uo pipefail

BASE="${1:-http://127.0.0.1:8031}"
SEED="${2:-ao3_work:30788489}"
pass=0
fail=0
skip=0

ok()   { pass=$((pass+1)); printf '  ok   %s\n' "$1"; }
bad()  { fail=$((fail+1)); printf '  FAIL %s\n' "$1"; }
note() { printf '  ..   %s\n' "$1"; }

code() { curl -s -o /dev/null -w '%{http_code}' --max-time 45 "$1" 2>/dev/null; }
# `grep -q` inside a pipeline exits early, which SIGPIPEs the writer; with
# `pipefail` that turns a match into a failure once the body exceeds the pipe
# buffer (64 KB). Match in the shell instead: no writer, no race.
has()  { case "$1" in *"$2"*) return 0 ;; *) return 1 ;; esac; }
hasi() { local hay=${1,,} needle=${2,,}; case "$hay" in *"$needle"*) return 0 ;; *) return 1 ;; esac; }
body() { curl -s --max-time 150 "$1" 2>/dev/null; }

stat=$(code "$BASE/api/v1/health")
if [ "$stat" != "200" ]; then
  # 503 is a real state (warming), but after 120s it is a failure.
  for _ in $(seq 1 24); do
    sleep 5
    stat=$(code "$BASE/api/v1/health")
    [ "$stat" = "200" ] && break
  done
fi
if [ "$stat" = "000" ]; then
  echo "UNREACHABLE: $BASE (not a verdict; fix reachability and re-run)"
  exit 2
fi
[ "$stat" = "200" ] && ok "health 200" || bad "health $stat"

health=$(body "$BASE/api/v1/health")
has "$health" '"index_loaded":true' && ok "index loaded" || bad "index not loaded: $health"

works=$(echo "$health" | sed -n 's/.*"works":\([0-9]*\).*/\1/p')
if [ -n "$works" ] && [ "$works" -gt 1000 ]; then ok "works=$works"; else bad "works=$works"; fi

# --- version header on every response
hdr=$(curl -sI --max-time 90 "$BASE/api/v1/stats")
hasi "$hdr" 'x-kindred-mirror-version:' && ok "mirror version header" || bad "no x-kindred-mirror-version"
hasi "$hdr" 'content-security-policy:' && ok "CSP header" || bad "no CSP header"
hasi "$hdr" 'x-content-type-options: nosniff' && ok "nosniff" || bad "no nosniff"

# --- api matrix
[ "$(code "$BASE/api/v1/stats")" = "200" ] && ok "stats" || bad "stats"
[ "$(code "$BASE/api/v1/mirror/status")" = "200" ] && ok "mirror status" || bad "mirror status"
[ "$(code "$BASE/api/v1/tags?q=slow%20burn")" = "200" ] && ok "tag search" || bad "tag search"
[ "$(code "$BASE/api/v1/tags?q=")" = "400" ] && ok "empty tag query is 400" || bad "empty tag query not 400"
[ "$(code "$BASE/api/v1/fandoms?limit=5")" = "200" ] && ok "fandoms" || bad "fandoms"
[ "$(code "$BASE/api/v1/search?q=worm")" = "200" ] && ok "search" || bad "search"
wstat=$(code "$BASE/api/v1/works/30788489")
[ "$wstat" = "200" ] && ok "work" || bad "work -> $wstat"
[ "$(code "$BASE/api/v1/works/1")" = "404" ] && ok "missing work is 404" || bad "missing work not 404"
[ "$(code "$BASE/api/v1/rerank/spec")" = "200" ] && ok "rerank spec" || bad "rerank spec"

# First call after a restart reads the mirror cold (a spinning disk, random
# seeks): measured, not failed. The SECOND call is the one that must be fast.
cold_t=$(curl -s -o /dev/null -w '%{time_total}' --max-time 180 "$BASE/api/v1/recommend?seed=$SEED&n=10" 2>/dev/null)
note "cold recommend ${cold_t}s (informational)"
rec=$(body "$BASE/api/v1/recommend?seed=$SEED&n=10")
n=$(echo "$rec" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(len(d.get("items",[])))' 2>/dev/null || echo 0)
if [ "$n" -ge 5 ]; then ok "recommend returned $n items"; else bad "recommend returned $n"; fi
printf '%s' "$rec" > /tmp/kindred-rec.json
python3 - <<'PY' && ok "recommend shape" || bad "recommend shape"
import json
d = json.load(open("/tmp/kindred-rec.json"))
assert d["meta"]["seed"]
assert d["items"], "no items"
assert all(i["evidence"] for i in d["items"]), "an item has no evidence"
assert all(i["id"] != d["meta"]["seed"] for i in d["items"]), "seed recommended to itself"
assert "embedding" in d["meta"]["degraded"]
assert d["meta"]["took_ms"] < 15000, f"warm recommend {d['meta']['took_ms']}ms"
PY

# --- pages, and the AO3 grammar they must carry
for path in "/" "/about" "/fandoms" "/search?q=worm" "/works/30788489"; do
  c=$(code "$BASE$path")
  [ "$c" = "200" ] && ok "page $path" || bad "page $path -> $c"
done

home=$(body "$BASE/")
has "$home" 'id="app"' && ok "app mount point" || bad "no app mount (body ${#home} bytes)"
has "$home" 'class="work blurb group"' && ok "AO3 blurb markup (ssr)" || bad "no AO3 blurb markup in SSR"
has "$home" 'id="header"' && ok "AO3 header region" || bad "no header"

work=$(body "$BASE/works/30788489")
has "$work" 'ul class="tags commas"' && ok "AO3 tag list" || bad "no tags.commas"
has "$work" 'dl class="stats"' && ok "AO3 stats dl" || bad "no dl.stats"
has "$work" 'rel="noopener noreferrer"' && ok "AO3 outbound links safe" || bad "outbound link without noopener"

recpage=$(body "$BASE/recommend?seed=$SEED")
has "$recpage" 'data-route="recommend"' && ok "recommend page" || bad "recommend page"
has "$recpage" 'aria-live' && bad "aria-live must be client-rendered, not SSR" || ok "no SSR aria-live duplication"

[ "$(code "$BASE/this/does/not/exist")" = "404" ] && ok "unknown page is 404" || bad "unknown page not 404"

# --- the old deployment must still answer, unchanged
if curl -s -o /dev/null --max-time 5 http://127.0.0.1:8019/healthz; then
  [ "$(code http://127.0.0.1:8019/healthz)" = "200" ] && ok "production 8019 still healthy" || bad "production 8019 unhealthy"
else
  note "skipped production 8019 check (not reachable from here)"
  skip=$((skip+1))
fi

# --- memory (RSS of the service, if this is the local host)
rss=$(ssh thinkcentre "systemctl show kindred-rs -p MemoryCurrent --value" 2>/dev/null || echo "")
if [ -n "$rss" ] && [ "$rss" != "[not set]" ]; then
  mib=$((rss/1024/1024))
  if [ "$mib" -lt 512 ]; then ok "rss ${mib} MiB"; else bad "rss ${mib} MiB over 512"; fi
else
  note "memory not measured here"
  skip=$((skip+1))
fi

echo
echo "GATE: $pass passed, $fail failed, $skip skipped"
[ "$fail" -eq 0 ] || exit 1
echo "GATE OK ($pass checks)"
