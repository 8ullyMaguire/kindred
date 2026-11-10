#!/usr/bin/env bash
# The deploy gate. Names the deployed instance's own behaviour; refuses to call
# an unreachable server a drifted one (exit 2 = SKIPPED, not FAIL).
set -uo pipefail

BASE="${1:-http://127.0.0.1:8031}"
SEED="${2:-ao3_work:30788489}"
pass=0
fail=0
skip=0

# H8: a result is only a verdict if the host could produce one. Three runs on 2026-11-10 failed on
# three different arms and every one was contention — the box was at load 73 on four cores because a
# darkhold build was running elsewhere — and a false red is how a real regression gets dismissed later.
# The check is its own script so it can be tested without running the gate: scripts/gate-precheck-test.sh.
precheck="$(bash "$(dirname "$0")/gate-precheck.sh" 2>&1)"
precheck_rc=$?
printf '  ..   %s\n' "$precheck"
if [ "$precheck_rc" -ne 0 ]; then
  printf 'NO VERDICT: refusing to score a run this host cannot support (exit 2, same as unreachable)\n'
  exit 2
fi

# Load can arrive during a run (it did on 2026-11-10: the gate started at 22 and the burst arm met 25.6),
# so an arm whose measurement is a *timing* asks again when it gets there instead of trusting the door.
host_busy() { ! bash "$(dirname "$0")/gate-precheck.sh" >/dev/null 2>&1; }

ok()   { pass=$((pass+1)); printf '  ok   %s\n' "$1"; }
bad()  { fail=$((fail+1)); printf '  FAIL %s\n' "$1"; }
note() { printf '  ..   %s\n' "$1"; }

# One retry on 000 (a timeout under memory pressure is not the same failure as
# a wrong status), and a 90 s ceiling because a cold tag scan can outlast 45.
# One budget for paths that build something the first time they are asked: /stats and the tag
# search both take ~2-4 minutes cold on this host (measured 127 s and 100 s on an idle one), and
# every 90-180 s budget in this file became a false failure under load. Overridable, because a
# gate that cannot be told "this host is slow" gets its timeouts raised one arm at a time.
SLOW="${KINDRED_GATE_SLOW:-400}"
code() {
  local c
  c=$(curl -s -o /dev/null -w '%{http_code}' --max-time "$SLOW" "$1" 2>/dev/null)
  if [ "$c" = "000" ]; then sleep 2; c=$(curl -s -o /dev/null -w '%{http_code}' --max-time "$SLOW" "$1" 2>/dev/null); fi
  printf '%s' "$c"
}
# `grep -q` inside a pipeline exits early, which SIGPIPEs the writer; with
# `pipefail` that turns a match into a failure once the body exceeds the pipe
# buffer (64 KB). Match in the shell instead: no writer, no race.
has()  { case "$1" in *"$2"*) return 0 ;; *) return 1 ;; esac; }
hasi() { local hay=${1,,} needle=${2,,}; case "$hay" in *"$needle"*) return 0 ;; *) return 1 ;; esac; }
body() { curl -s --max-time "$SLOW" "$1" 2>/dev/null; }
# Count occurrences of a fixed string. Used where the check must fail on an
# EMPTY result: a page title proves the route exists, not that it has data —
# which is how /author shipped returning zero works for every byline.
cnt() { printf '%s' "$1" | grep -o -- "$2" | wc -l | tr -d ' '; }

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

# The state DB is a second file with a second contract, and how it is being read
# is a fact a reader should be able to see: "immutable" means the port has told
# SQLite no writer can change it, which is only true while the Go build is
# archived. If that string changes, the access path changed.
case "$health" in
  *'"state_db":"immutable"'*) ok "health names the state DB mode (immutable)";;
  *'"state_db":"readonly"'*)  ok "health names the state DB mode (readonly)";;
  *) bad "health does not name the state DB mode";;
esac

works=$(echo "$health" | sed -n 's/.*"works":\([0-9]*\).*/\1/p')
if [ -n "$works" ] && [ "$works" -gt 1000 ]; then ok "works=$works"; else bad "works=$works"; fi

# --- version header on every response
# One probe, retried: a single connection failure at gate start reported three header
# failures at once, which reads as "the middleware is gone" when the truth is "the socket
# was not there yet". A header check must fail on the header, not on the transport.
# The probe is /health, not /stats: every response carries the middleware's headers, and /stats is
# a cold aggregation that has blocked past the budget on first contact — which then read as three
# missing headers at once. A header check must fail on the header.
hdr=""
for attempt in 1 2 3; do
  hdr=$(curl -sI --max-time 90 "$BASE/api/v1/health")
  hasi "$hdr" 'content-security-policy:' && break
  sleep 2
done
hasi "$hdr" 'x-kindred-mirror-version:' && ok "mirror version header" || bad "no x-kindred-mirror-version"
hasi "$hdr" 'content-security-policy:' && ok "CSP header" || bad "no CSP header"
hasi "$hdr" 'x-content-type-options: nosniff' && ok "nosniff" || bad "no nosniff"

# --- api matrix
# /stats is the second cold aggregation (measured 127 s cold, 0.5 ms warm on this corpus), so
# it gets the same treatment as the tag scan: a budget wide enough for the scan, the seconds
# printed, and a NAMED line while it is slow.
stats_t0=$(date +%s)
stats_code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 400 "$BASE/api/v1/stats")
stats_s=$(( $(date +%s) - stats_t0 ))
[ "$stats_code" = "200" ] && ok "stats (${stats_s}s cold)" || bad "stats (answered $stats_code after ${stats_s}s)"
[ "$stats_code" = "200" ] && [ "$stats_s" -gt 30 ] \
  && echo "  ..   NAMED: cold /stats took ${stats_s}s (backlog: cold aggregation latency)"
[ "$(code "$BASE/api/v1/mirror/status")" = "200" ] && ok "mirror status" || bad "mirror status"
# The search snapshot is 505 MB and page-faults on first touch: 0.23 s once warm,
# tens of seconds cold on this disk. Two attempts, or the gate measures the page cache.
# The first tag query of a run pays a full scan of the tag_work table; every later one is a
# lookup. Measured on this host: 100 s cold, 0.14 s warm (and 327 s cold while four CPU-bound
# jobs ran beside it). The contract is a 200, so the arm asserts that with a budget wide enough
# for the cold scan and PRINTS the seconds — a slow page must read as a slow page, not as a dead
# socket, and not as a green tick either.
tags_t0=$(date +%s)
tags_code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 400 "$BASE/api/v1/tags?q=slow%20burn")
tags_s=$(( $(date +%s) - tags_t0 ))
[ "$tags_code" = "200" ] && ok "tag search (${tags_s}s cold)" || bad "tag search (answered $tags_code after ${tags_s}s)"
[ "$tags_code" = "200" ] && [ "$tags_s" -gt 30 ] \
  && echo "  ..   NAMED: cold tag search took ${tags_s}s (backlog: search/author/underrated latency)"
[ "$(code "$BASE/api/v1/tags?q=")" = "400" ] && ok "empty tag query is 400" || bad "empty tag query not 400"
[ "$(code "$BASE/api/v1/fandoms?limit=5")" = "200" ] && ok "fandoms" || bad "fandoms"
[ "$(code "$BASE/api/v1/search?q=worm")" = "200" ] && ok "search" || bad "search"

# Q1 — a column-scoped phrase must CONSTRAIN the column, not just match it somewhere. Before
# this, the only way to search a title was to search every indexed column and hope; the arm
# therefore checks the returned titles, not the hit count.
curl -s --max-time "$SLOW" "$BASE/api/v1/search?q=title:%22lighthouse%22&n=20" > /tmp/kindred-title.json 2>/dev/null
python3 - <<'PY' && ok "search: title: constrains the title column" || bad "search: title: does not constrain (or returned nothing)"
import json
d = json.load(open("/tmp/kindred-title.json"))
works = d.get("works") or []
assert works, f"no works (count={d.get('count')})"
bad = [w.get("title","") for w in works if "lighthouse" not in w.get("title","").lower()]
assert not bad, f"titles without the word: {bad[:3]}"
PY
curl -s --max-time "$SLOW" "$BASE/api/v1/search?q=summary:%22smiled%20weakly%22&n=5" > /tmp/kindred-summary.json 2>/dev/null
python3 - <<'PY' && ok "search: summary: finds text that only exists in the summary" || bad "search: summary: found nothing"
import json
d = json.load(open("/tmp/kindred-summary.json"))
assert (d.get("count") or 0) >= 1, f"count={d.get('count')}"
PY

wstat=$(code "$BASE/api/v1/works/30788489")
[ "$wstat" = "200" ] && ok "work" || bad "work -> $wstat"
[ "$(code "$BASE/api/v1/works/1")" = "404" ] && ok "missing work is 404" || bad "missing work not 404"
[ "$(code "$BASE/api/v1/rerank/spec")" = "200" ] && ok "rerank spec" || bad "rerank spec"

# First call after a restart reads the mirror cold (a spinning disk, random
# seeks): measured, not failed. The SECOND call is the one that must be fast.
# A freshly restarted server runs its own warm-up in the background (measured 75 s on a loaded
# host). Timing a request while that runs measures the warm-up: on a restart 15 s before the gate,
# the "warm" call here took 44.7 s and tripped the 15 s budget below, while the same request
# answered in 43 ms a minute later. So wait for the instance to say it is warm, and say how long
# that took — and treat "never warm" as the failure it is.
warm_seen=0
warm_t0=$(date +%s)
for _ in $(seq 1 300); do
  hasi "$(curl -s --max-time 20 "$BASE/api/v1/health")" '"warm":true' && { warm_seen=1; break; }
  sleep 1
done
warm_s=$(( $(date +%s) - warm_t0 ))
if [ "$warm_seen" = "1" ]; then
  ok "the instance reports warm after ${warm_s}s (before any timing)"
else
  bad "the instance never reported warm within ${warm_s}s — its warm-up is stuck, not slow"
fi
cold_t=$(curl -s -o /dev/null -w '%{time_total}' --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED&n=10" 2>/dev/null)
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

# --- P1 pages (mirror reads)
p1() { # path, marker, [status]
  local path="$1" want="${3:-200}" body code
  code=$(curl -s -o /tmp/gate-body -w '%{http_code}' --max-time "$SLOW" "$BASE$path" 2>/dev/null)
  body=$(cat /tmp/gate-body 2>/dev/null)
  if [ "$code" = "$want" ] && { [ -z "$2" ] || has "$body" "$2"; }; then
    ok "page $path"
  else
    # On a failure keep the body. "It passed when I retried it" is not a cause, and
    # this is the second time a /rank marker has gone missing without a body to look
    # at; a retry destroys the only evidence.
    slug=$(echo "$path" | tr -c 'a-zA-Z0-9' '_')
    printf '%s' "$body" > "/tmp/gate-fail-$slug.html" 2>/dev/null
    bad "page $path -> $code${2:+ (marker missing: want '$2')} [body: /tmp/gate-fail-$slug.html $(printf '%s' "$body" | wc -c) bytes]"
  fi
}

p1 "/neighbours" "Name a tag"

nb=$(body "$BASE/neighbours?tag=slow%20burn")
[ "$(cnt "$nb" 'lift ')" -ge 5 ] && ok "neighbours carry lift statistics" || bad "neighbours: no lift rows"
[ "$(cnt "$nb" 'lift [2-9]\.')" -ge 1 ] && ok "neighbours include a lift above 2x" || bad "neighbours: no lift above 2x"

rep=$(body "$BASE/neighbours?tag=slow%20burn&mode=repel")
[ "$(cnt "$rep" 'lift ')" -ge 5 ] && ok "repel mode lists rows" || bad "repel mode: no rows"
[ "$(cnt "$rep" 'lift 0\.00\|never together')" -ge 1 ] && ok "repel mode finds a genuinely absent tag" || bad "repel mode: no zero-lift rows"

# W2: NPMI is bounded, weak pairs say so, and shrinkage does not touch a pair
# with 592 shared works. Note the min=20 run: at the default min=200 the smallest
# expectation in this mirror is ~20, so the under-powered branch is unreachable —
# a gate that never enters the branch is not testing it.
npmi_vals=$(printf '%s' "$nb" | grep -o 'NPMI -\{0,1\}[0-9][0-9.]*' | awk '{print $2}')
n_npmi=$(printf '%s\n' "$npmi_vals" | grep -c . || true)
[ "$n_npmi" -ge 3 ] && ok "neighbours carry NPMI ($n_npmi values)" || bad "neighbours: no NPMI values"
oob=$(printf '%s\n' "$npmi_vals" | awk '$1 < -1.0001 || $1 > 1.0001' | head -1)
[ -z "$oob" ] && ok "NPMI stays inside [-1,1]" || bad "NPMI out of range: $oob"
has "$nb" 'lift 5.69' && ok "a well-supported pair keeps its raw lift" || bad "slow romance lift changed by shrinkage"
# A seed with ~2,484 works makes the smallest head candidate expect ~4.3 shared
# works: that is the window where expected lands in [1,5) and the page must say
# "under-powered" instead of printing a confident ratio. With a 12,000-work seed
# the smallest possible expectation is ~20, so this branch cannot be reached at all.
up=$(body "$BASE/neighbours?tag=alpha%2Fbeta%2Fomega%20dynamics&mode=repel&n=200&min=20")
has "$up" 'under-powered' && ok "weak pairs are marked under-powered (G2)" || bad "no under-powered marking"

# W1: a zero only means opposition within one kind of tag. Two fandoms that never
# meet are different shelves, not opposed taste — that was the lie on this page.
has "$rep" 'same kind (freeforms)' && ok "repel groups rows by tag kind" || bad "repel: no same-kind grouping"
has "$rep" 'Different kind of tag' && ok "repel separates other kinds into their own block" || bad "repel: no different-shelf block"
# The payload rides inside a data-boot attribute, so quotes are escaped; match the
# escaped form, not a bare word — the page's own prose contains "opposed taste".
has "$rep" 'verdict&quot;:&quot;opposed' && ok "repel names genuine opposition" || bad "repel: nothing labelled opposed"
has "$rep" 'different shelf' && ok "repel labels the different-shelf case" || bad "repel: no different-shelf label"

# A fandom seed: rows must declare their kind (the mirror is sparse on fandom-type
# assignments, so demanding a same-kind neighbour here would test the data, not
# the rule — the rule itself is unit-tested in tests/repel_test.rs).
fb=$(body "$BASE/neighbours?tag=harry%20potter%20-%20j.%20k.%20rowling&mode=repel")
has "$fb" 'type&quot;:&quot;' && ok "fandom seed rows declare their kind" || bad "fandom seed: rows carry no kind"

# W3: algorithms are weight profiles selected by URL. Two must differ on the same
# seed (a name that changes nothing is a lie in a menu), and the default must not
# have moved for a pinned seed.
a1=$(body "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3")
a2=$(body "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3&algo=overlap")
a3=$(body "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3&algo=canon")
# Item ids only: a bare `"id"` grep also catches the seed and evidence rows, which
# is how the first version of this check compared two identical seed ids and called
# canon "the default order".
ids3() { printf '%s' "$1" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(",".join(str(i["id"]) for i in d["items"][:3]))'; }
[ "$(ids3 "$a1")" != "$(ids3 "$a2")" ] && ok "algorithms change the ranking (overlap differs from default)" || bad "algo=overlap returned the default order"
[ "$(ids3 "$a1")" != "$(ids3 "$a3")" ] && ok "algorithms change the ranking (canon differs from default)" || bad "algo=canon returned the default order"
has "$a1" '"tune":"full"' && ok "default tune unchanged for a pinned seed" || bad "default tune moved"
has "$a2" '"tune":"overlap"' && ok "the chosen algorithm is named in meta" || bad "meta does not name the algorithm"
has "$a2" '"pool_cached":true' && ok "a second algorithm reuses the cached pool" || bad "pool cache did not hit"
a4=$(body "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3&algo=deep-cut&w.popularity=0.5")
has "$a4" '"tune":"deep-cut*"' && ok "per-weight overrides apply to a named algorithm" || bad "w. override did not apply"
a5=$(body "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3&algo=nonsense")
has "$a5" 'unknown algorithm' && ok "an unknown algorithm is refused with the known names" || bad "unknown algorithm was not refused"
has "$a5" 'together, overlap, apart' && ok "the refusal lists the algorithms" || bad "refusal does not list them"

# W4: the disagreement view, and the promotion gate refusing to promote on a
# sample that cannot support a decision.
# W5: an eval run records a per-reader dump and a summary with an interval, and
# /eval lists it. A run below the reader floor must refuse.
# A fresh eval run loads the whole index in a second process: measured 10+ minutes on
# this host when it is busy, and it is a MEASUREMENT, not a regression check. It runs
# only when asked (KINDRED_GATE_EVAL=1); what the gate always asserts is that a recorded
# run is listed and carries its verdict, which is the surface that can regress.
if [ "${KINDRED_GATE_EVAL:-0}" = "1" ]; then
  dumpf=$(mktemp)
  ev=$(/usr/local/bin/kindred-rs eval --algo overlap --against full --readers 5 --k 5 --dump-users "$dumpf" 2>&1)
  linecount=$(wc -l < "$dumpf" | tr -d ' ')
  [ "$linecount" -ge 5 ] && ok "eval --dump-users writes one line per reader ($linecount)" || bad "eval dump had $linecount lines for 5 readers"
  has "$ev" '95% CI' && ok "eval prints a confidence interval" || bad "eval printed no interval"
  has "$ev" 'NO-VERDICT' && ok "eval refuses NO VERDICT below the reader floor" || bad "eval claimed a verdict on 5 readers"
  # FB1c: an arm is only a measurement if the report says which pull it ran. A neutral arm and a
  # leaned arm that print the same label are one run compared with itself, and the interval then
  # reads as a measured tie.
  has "$ev" 'g=off' && ok "eval names a neutral arm as g=off" || bad "eval did not name the neutral arm"
  evg=$(/usr/local/bin/kindred-rs eval --algo overlap --against full --readers 5 --k 5 --gravity 0.12 2>&1)
  has "$evg" 'g=0.12' && ok "eval names the pull it measured (g=0.12)" || bad "eval did not name g=0.12"
  rm -f "$dumpf"
else
  ok "eval run skipped (KINDRED_GATE_EVAL=1 runs it; it costs minutes and is a measurement)"
fi

dg=$(body "$BASE/disagree?seed=30788489&a=overlap&b=canon&n=10")
has "$dg" 'gap ' && ok "disagreement view ranks the gaps" || bad "disagree: no gap rows"
has "$dg" 'overlap vs canon' && ok "disagreement view names both algorithms" || bad "disagree: headings missing"
has "$dg" 'only_in_a' && ok "disagreement view reports works unique to each side" || bad "disagree: no exclusivity counts"

promo=$(/usr/local/bin/kindred-rs promote --algo canon --readers 5 --k 5 2>&1)
prc=$?
if [ "$prc" -ne 0 ] && has "$promo" 'NO-VERDICT'; then
  ok "promotion refuses NO VERDICT on 5 readers (exit $prc)"
else
  bad "promotion did not refuse on a 5-reader sample (exit $prc)"
fi
has "$promo" '95% CI' && ok "promotion prints the interval it decided on" || bad "promotion printed no interval"

# W6: the parity gate must REFUSE. The replay reproduces a single fold per period;
# the ratings in the table are the product of more than one (a work with one
# recorded comparison sits at phi 222.57, below the 247.19 floor one fold can reach).
# So the check asserts the refusal, not a pass: a parity check that cannot fail is
# not a check.
COPY=/home/alvaro/build-tmp/kindred-copy.db
if [ -f "$COPY" ]; then
  par=$(/usr/local/bin/kindred-rs arena-parity --db "$COPY" 2>&1)
  prc=$?
  if [ "$prc" -ne 0 ] && has "$par" 'PARITY FAILED'; then
    ok "arena parity refuses on the recorded ratings (exit $prc)"
  else
    bad "arena parity did not refuse (exit $prc) — writes must not be enabled on this"
  fi
  has "$par" 'max |dmu|' && ok "arena parity reports its deltas" || bad "arena parity printed no deltas"
  # And the pages that write must still say no.
  # /arena was a 410 while the port read the mirror read-only. Voting writes one line per vote to
  # a file, so the page ships; what must stay true is that it names the state it is in rather than
  # implying a live ladder. (This arm asserted the 410 for a release after the page shipped — it
  # only ran on hosts that happened to have a state DB copy, which is how a stale arm survives.)
  w=$(code "$BASE/arena")
  [ "$w" = "200" ] && ok "the arena page answers (it stopped being a 410 when voting shipped)" \
    || bad "the arena page answered $w"
  has "$(curl -s --max-time "$SLOW" "$BASE/arena")" 'cast here' \
    && ok "the arena page says how many votes it holds" \
    || bad "the arena page does not say how many votes it holds"
else
  skip "arena parity (no state DB copy at $COPY)"
fi

# W7: backup/restore drill — a restored copy must serve /leaderboard identically.
# Both this and the load test measure the ORIGIN, not the public hostname: through
# Cloudflare the drill would compare two URLs behind one WAF, and the load test
# already proved it (120 requests from one IP answered 403 from the edge, which says
# nothing about the server).
ORIGIN="${KINDRED_ORIGIN:-http://127.0.0.1:8030}"
drill=$(KINDRED_BASE="$ORIGIN" bash "$(dirname "$0")/backup-drill.sh" 2>&1)
drc=$?
if [ "$drc" -eq 0 ] && has "$drill" 'drill ok'; then
  ok "backup/restore drill: restored copy serves /leaderboard identically"
elif [ "$drc" -ne 0 ] && host_busy; then
  # exit 28 is curl's timeout: the restored copy did not answer in time on a loaded host. The drill
  # already refuses to call that a difference; the gate refuses to call it a regression.
  note "backup/restore drill skipped: exit $drc while the host is over its load threshold"
else
  bad "backup/restore drill failed (exit $drc)"
fi

# R8: the HTML pages obey the same budget as the API. A throwaway instance with a budget
# of 3 proves the mechanism without rate-limiting the gate or the reader.
lim=$(KINDRED_BIN="${KINDRED_BIN:-/usr/local/bin/kindred-rs}" bash "$(dirname "$0")/limit-drill.sh" 2>&1)
lrc=$?
if [ "$lrc" -eq 0 ] && has "$lim" 'limit drill ok'; then
  ok "R8: /works and /recommend are rate limited with Retry-After (drill on a budget of 3)"
else
  bad "R8 limit drill failed (exit $lrc): $(printf '%s' "$lim" | grep -c '^FAIL' ) failing assertion(s): $(printf '%s' "$lim" | grep '^FAIL' | head -2 | tr '\n' ' ')"
fi

# W7: load test with the rule stated in the script, not after the numbers.
# R22: /stats is a page whose pictures must add up to the numbers beside them.
stats_html=$(curl -s --max-time "$SLOW" "$BASE/stats")
stats_tmp=$(mktemp); printf '%s' "$stats_html" > "$stats_tmp"
stats_api=$(curl -s --max-time "$SLOW" "$BASE/api/v1/stats")
printf '%s' "$stats_api" > "$stats_tmp.api"
statsres=$(python3 - "$stats_tmp" "$stats_tmp.api" <<'PY'
import json, re, sys
html = open(sys.argv[1], encoding="utf-8").read()
try:
    api = json.load(open(sys.argv[2], encoding="utf-8"))
except Exception as e:
    print(f"api-parse-failed {e}"); raise SystemExit

def chart(name):
    m = re.search(r'data-chart="%s" data-sum="(\d+)"' % name, html)
    if not m:
        return None, None
    declared = int(m.group(1))
    # Scope the bars to THIS svg: counting over the whole document reads both charts
    # together and reports a double total (measured: 232,866 = 2 x 116,433).
    start = m.start()
    end = html.find("</svg>", start)
    segment = html[start:end if end != -1 else len(html)]
    counts = [int(c) for c in re.findall(
        r'data-label="[^"]*" data-count="(\d+)"', segment)]
    return declared, counts

bad = []
tw = re.search(r'data-total-works="(\d+)"', html)
if not tw:
    bad.append("no data-total-works")
elif int(tw.group(1)) != api["totals"]["works"]:
    bad.append(f"page works {tw.group(1)} != api {api['totals']['works']}")
sums = []
for name in ("words", "kudos"):
    declared, counts = chart(name)
    if declared is None:
        bad.append(f"no {name} chart")
        continue
    if not counts:
        bad.append(f"{name} chart has no bars")
        continue
    if sum(counts) != declared:
        bad.append(f"{name} bars sum {sum(counts)} != declared {declared}")
    sums.append(f"{name}={declared}")
print(f"charts=2 {' '.join(sums)} bad={len(bad)} {' '.join(bad[:3])}")
PY
)
rm -f "$stats_tmp" "$stats_tmp.api"
case "$statsres" in
  *"bad=0"*) ok "R22: /stats draws both charts and their bars add up ($(printf '%s' "$statsres" | sed -E 's/.*words=([0-9]+) kudos=([0-9]+).*/words \1, kudos \2/') works)" ;;
  *) bad "R22: /stats failed ($statsres)" ;;
esac
if printf '%s' "$stats_html" | grep -q '<svg' && printf '%s' "$stats_html" | grep -q 'data-total-fandoms'; then
  ok "R22: /stats is server-rendered SVG with the totals beside it"
else
  bad "R22: /stats has no inline SVG"
fi

# R21: the computed shelves are subscribable, and the OPML names only feeds that answer.
opml=$(curl -s --max-time "$SLOW" "$BASE/feed.opml")
opml_tmp=$(mktemp); printf '%s' "$opml" > "$opml_tmp"
opmlres=$(python3 - "$opml_tmp" "$BASE" <<'PY'
import sys, urllib.request, xml.etree.ElementTree as ET
path, base = sys.argv[1], sys.argv[2]
try:
    root = ET.parse(path).getroot()
except Exception as e:
    print(f"parse-failed {e}"); raise SystemExit
feeds = [o.get("xmlUrl") for o in root.iter("outline") if o.get("xmlUrl")]
feeds = [f for f in feeds if f]
bad = []
items = 0
for f in feeds:
    # The OPML carries absolute URLs (what a reader needs); the gate fetches the SAME
    # origin it is testing, so a local run never measures the public one by accident.
    url = f"{base}{f}" if f.startswith("/") else f.replace(
        "https://kindred.polarisocial.xyz", base, 1)
    last = None
    for attempt in range(2):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "kindred-gate/1.0"})
            with urllib.request.urlopen(req, timeout=90) as r:
                body = r.read().decode("utf-8", "replace")
                if r.status != 200:
                    last = f"{f}->{r.status}"
                    continue
                sub = ET.fromstring(body)
                n = len(list(sub.iter("item")))
                items += n
                last = None if n else f"{f}->0 items"
                break
        except Exception as e:
            # One retry with a generous timeout: the blocking pool can sit behind an earlier
            # cold-pool arm for minutes, and a client-side timeout says nothing about the
            # feed. A 500 or an empty feed still fails, on both attempts.
            last = f"{f}->{e}"
    if last:
        bad.append(last)
print(f"feeds={len(feeds)} items={items} bad={len(bad)} {' '.join(bad[:3])}")
PY
)
rm -f "$opml_tmp"
case "$opmlres" in
  *"feeds="*" bad=0"*) ok "R21: /feed.opml lists $(printf '%s' "$opmlres" | sed -E 's/.*feeds=([0-9]+).*/\1/') feeds, all answering 200 with items ($(printf '%s' "$opmlres" | sed -E 's/.*items=([0-9]+).*/\1/') items)" ;;
  *) bad "R21: /feed.opml or a feed under it failed ($opmlres)" ;;
esac
if printf '%s' "$opml" | grep -q '/feed/shelf/hidden-gem.xml'; then
  ok "R21: the OPML names the computed shelves, not only tag feeds"
else
  bad "R21: no shelf feed in the OPML"
fi
shelf_bad=$(curl -s -o /tmp/gate_shelf_bad.txt -w '%{http_code}' --max-time 30 "$BASE/feed/shelf/nope.xml")
if [ "$shelf_bad" = "400" ] && grep -q 'hidden-gem' /tmp/gate_shelf_bad.txt; then
  ok "R21: an unknown shelf is refused and names the shelves that exist"
else
  bad "R21: unknown shelf answered $shelf_bad without naming the real shelves"
fi

# R23: today's pick is the SAME work for every visitor, and it names its own evidence.
t1=$(body "$BASE/today")
tid1=$(printf '%s' "$t1" | grep -oE 'id="work_[0-9]+"' | head -1 | sed 's/[^0-9]//g')
t2=$(body "$BASE/today")
tid2=$(printf '%s' "$t2" | grep -oE 'id="work_[0-9]+"' | head -1 | sed 's/[^0-9]//g')
if [ -n "${tid1:-}" ] && [ "$tid1" = "$tid2" ]; then
  ok "R23: /today is deterministic for the day (work $tid1, two fetches agree)"
else
  bad "R23: /today answered ${tid1:-nothing} then ${tid2:-nothing} — not deterministic"
fi
if printf '%s' "$t1" | # the apostrophe arrives HTML-escaped, so match any short gap rather than one character
  grep -qE 'data-today>Today.{0,8}s pick for [0-9]{4}-[0-9]{2}-[0-9]{2} \(mirror [0-9]{4}-[0-9]{2}-[0-9]{2}@[0-9]+\)'; then
  ok "R23: /today states the date and the mirror version in its own HTML"
else
  bad "R23: /today does not state its date and mirror version"
fi
cache_hdr=$(curl -s -D - -o /dev/null --max-time 30 "$BASE/today" | grep -i '^cache-control:')
case "$cache_hdr" in
  *max-age=*) ok "R23: /today is cacheable ($(printf '%s' "$cache_hdr" | tr -d '\r'))" ;;
  *) bad "R23: /today sends no Cache-Control max-age" ;;
esac

# R24: read the room prints three medians for a real fandom, and refuses an unknown one by
# name rather than printing zeros — a median of nothing is not 0, it is "no works".
room=$(body "$BASE/room?fandom=Naruto")
if printf '%s' "$room" | grep -qE 'data-room>[0-9,]+ works tagged .*Naruto.*median one is [0-9,]+ words, [0-9,]+ kudos, [0-9,]+ hits'; then
  ok "R24: /room names the works and the three medians ($(printf '%s' "$room" | grep -oE 'median one is [0-9,]+ words' | head -1))"
else
  bad "R24: /room did not print its median sentence"
fi
room_bad=$(body "$BASE/room?fandom=NoSuchFandomZZZ")
if printf '%s' "$room_bad" | grep -q 'No work in this mirror is tagged'; then
  ok "R24: /room refuses an unknown fandom by name instead of printing zeros"
else
  bad "R24: /room printed something for a fandom that does not exist"
fi

# R19: WCAG 2.1 AA, the half a machine can decide. The audit lives in its own script so a
# reader can run it alone; the gate reports its assertion count rather than "a11y ok".
a11y=$(bash "$(dirname "$0")/a11y.sh" "$BASE" 2>&1)
if has "$a11y" '0 failed'; then
  n=$(printf '%s' "$a11y" | sed -n 's/^A11Y: \([0-9]*\) passed.*/\1/p')
  ok "R19: accessibility audit passes (${n:-?} assertions)"
else
  bad "R19: accessibility audit: $(printf '%s' "$a11y" | grep 'FAIL' | head -3 | tr '\n' ' ')"
fi

# H6/H5: a burst must cost refusals, not the process. Measured 2026-11-10: a flood against a 1024 soft
# fd limit produced "accept error: Too many open files" and every request timed out afterwards. The bound
# is KINDRED_MAX_CONCURRENCY (default 96) with a 503 envelope, health exempt. Pre-registered arms are the
# four the script prints; it exits 0 only when all four hold, so this line can fail.
burst=$(python3 "$(dirname "$0")/burst-test.py" "$ORIGIN" 300 2>&1)
brc=$?
if [ "$brc" -eq 0 ] && printf '%s' "$burst" | grep -q "BURST PASS"; then
  ok "a 300-connection burst is refused, not fatal ($(printf '%s' "$burst" | grep -o '[0-9]* refused' | head -1); $(printf '%s' "$burst" | grep -o 'admitted: [0-9]*, answered: [0-9]* ([0-9]*%)' | head -1))"
elif [ "$brc" -eq 2 ]; then
  # The instrument refused because the host cannot measure admission latency right now. That is not
  # a regression in the bound, and calling it one is how the last three false reds happened.
  note "burst arm skipped: $(printf '%s' "$burst" | grep -o 'NO VERDICT (host busy[^)]*)' | head -1)"
else
  bad "burst of 300 connections: $(printf '%s' "$burst" | tr '\n' ' ' | cut -c1-300)"
fi
load=$(python3 "$(dirname "$0")/load-test.py" "$ORIGIN" 120 4 2>&1)
lrc=$?
if [ "$lrc" -eq 0 ] && has "$load" 'LOAD PASS'; then
  line=$(printf '%s' "$load" | grep 'p50')
  ok "load test passes its stated rule (${line## } )"
else
  bad "load test failed: $(printf '%s' "$load" | tail -2 | tr '\n' ' ')"
fi
# A9: opposing works. The page must (a) say what it wants when given nothing, (b) rank by
# shared readers and then by FEWEST tags in common, and (c) honour min_shared in the sentences
# it prints — a reason that disagrees with the filter is worse than no reason.
#
# Every fetch here is curl and every assertion reads the saved bytes: python's urllib UA is
# refused 403 by Cloudflare on the public hostname, and a transport refusal is not a product
# failure. The gate learns that the hard way once per host otherwise.
curl -s --max-time "$SLOW" "$BASE/opposing?seed=ao3_work:30788489&min_shared=3" > /tmp/gate_opp.html
curl -s --max-time "$SLOW" "$BASE/opposing?seed=ao3_work:59865964&min_shared=3" > /tmp/gate_opp_b.html
if grep -q 'data-opposing' /tmp/gate_opp.html; then
  ok "A9: /opposing names how many works share readers with the seed"
else
  bad "A9: /opposing has no data-opposing note"
fi
python3 - <<'PY' || bad "A9: opposing works did not rank by readers then by fewest tags"
import re
h = open("/tmp/gate_opp.html", encoding="utf-8").read()
h2 = open("/tmp/gate_opp_b.html", encoding="utf-8").read()
def rows(page):
    out = []
    for m in re.finditer(r'id="work_(\d+)"', page):
        nxt = page.find('id="work_', m.end())
        seg = page[m.start(): nxt if nxt != -1 else len(page)]
        w = re.search(r'class="why">([^<]*)', seg)
        if not w:
            continue
        t = w.group(1)
        sh = re.search(r'(\d+) shared reader', t)
        tg = re.search(r'(\d+) tags? in common', t)
        if sh and tg:
            out.append((int(sh.group(1)), int(tg.group(1))))
    return out
r = rows(h)
assert len(r) >= 3, f"only {len(r)} ranked works: {r}"
assert all(sh >= 3 for sh, _ in r), f"a work below the floor was shown: {r}"
for a, b in zip(r, r[1:]):
    assert (a[0], -a[1]) >= (b[0], -b[1]), f"order broken at {a} -> {b}"
f1 = re.search(r'id="work_(\d+)"', h)
f2 = re.search(r'id="work_(\d+)"', h2)
assert f2, "second seed produced no work"
assert f1 and f1.group(1) != f2.group(1), (
    f"two seeds answered with the same first work {f1.group(1) if f1 else '?'}: the page is not "
    "reading the seed")
print(f"A9: {len(r)} ranked works, order {r[:3]}...")
PY
# An unknown seed is answered, not crashed: the page says so by name.
ou=$(curl -s -o /tmp/gate_opp2.html -w '%{http_code}' --max-time "$SLOW" "$BASE/opposing?seed=ao3_work:1&min_shared=3")
if [ "$ou" = "200" ] && grep -q 'data-opposing' /tmp/gate_opp2.html; then
  ok "A9: a seed with no co-readers is refused in words, not by crashing"
else
  bad "A9: an empty seed answered $ou without a note"
fi

# A10: more like this, less like that. The page prints both ranks per work, so the gate can
# recompute the ordering from the sentences and check the SIGN: a work near the top of the
# pool you dislike must sink, not rise. Fetches by curl, assertions on saved bytes (see A9).
curl -s --max-time 300 "$BASE/mix?like=ao3_work:30788489&unlike=ao3_work:59865964&pool=120" > /tmp/gate_mix.html
curl -s --max-time 300 "$BASE/mix?like=ao3_work:59865964&unlike=ao3_work:30788489&pool=120" > /tmp/gate_mix_swap.html
if grep -q 'data-mix' /tmp/gate_mix.html; then
  ok "A10: /mix names how many candidates it compared"
else
  bad "A10: /mix has no data-mix note"
fi
python3 - <<'PY' || bad "A10: /mix ordering does not follow rank difference"
import re
h = open("/tmp/gate_mix.html", encoding="utf-8").read()
swap = open("/tmp/gate_mix_swap.html", encoding="utf-8").read()
def rows(page):
    out = []
    for m in re.finditer(r'id="work_(\d+)"', page):
        nxt = page.find('id="work_', m.end())
        seg = page[m.start(): nxt if nxt != -1 else len(page)]
        w = re.search(r'class="why">([^<]*)', seg)
        if not w:
            continue
        t = w.group(1).replace("&#39;", "'")
        l = re.search(r'rank (\d+) of (\d+) for the seed you like', t)
        u = re.search(r'rank (\d+) of (\d+) for the one you don', t)
        if not l:
            continue
        total = int(l.group(2))
        lv = (total - int(l.group(1))) / total
        uv = (total - int(u.group(1))) / total if u else 0.0
        out.append((m.group(1), lv - uv))
    return out
r = rows(h)
assert len(r) >= 3, f"only {len(r)} ranked works"
for (a, sa), (b, sb) in zip(r, r[1:]):
    assert sa >= sb - 1e-9, f"order violates rank-difference {a}={sa:.4f} -> {b}={sb:.4f}"
fs = re.search(r'id="work_(\d+)"', swap)
f1 = re.search(r'id="work_(\d+)"', h)
assert fs and f1 and fs.group(1) != f1.group(1), "swapping like/unlike changed nothing"
print(f"A10: {len(r)} works, rank difference monotone, swapping the seeds changes the first work")
PY
mx=$(curl -s -o /tmp/gate_mix2.html -w '%{http_code}' --max-time "$SLOW" "$BASE/mix?like=ao3_work:30788489")
if [ "$mx" = "200" ] && grep -q 'data-mix' /tmp/gate_mix2.html; then
  ok "A10: one seed is refused in words, naming the two-seed form"
else
  bad "A10: a half-specified /mix answered $mx without a note"
fi
# both surfaces stay out of the index: they are queries, not pages
grep -q 'noindex' /tmp/gate_mix.html && ok "A10: /mix is noindex (a query, not a page)" \
  || bad "A10: /mix is indexable"

# A7: the fandom-level verdict. Freeform vocabulary, not co-occurrence — so the arm checks the
# SECTION exists for a fandom the sidecar covers, that the sentences carry real cosines in
# order, that a NON-fandom tag gets no section at all, and that the page admits its coverage.
nb=$(curl -s --max-time "$SLOW" "$BASE/neighbours?tag=star%20wars%20-%20all%20media%20types")
printf '%s' "$nb" > /tmp/gate_nb.html
if grep -q 'data-fandom-verdict' /tmp/gate_nb.html; then
  ok "A7: a covered fandom gets a fandom-level verdict"
else
  bad "A7: no fandom-level verdict for a fandom the sidecar covers"
fi
python3 - <<'PY' || bad "A7: the verdict rows are not cosines, or are not ordered"
import re
h = open("/tmp/gate_nb.html", encoding="utf-8").read()
sec = re.search(r'<section class="fandom-verdict".*?</section>', h, re.S)
assert sec, "no verdict section"
body = sec.group(0)
cos = [float(x) for x in re.findall(r'data-cosine="([0-9.]+)"', body)]
assert len(cos) >= 8, f"only {len(cos)} scored rows: {cos}"
assert all(0.0 < c <= 1.0 for c in cos), f"a cosine outside (0,1]: {cos}"
lits = re.findall(r'cosine ([0-9.]+)', body)
assert len(lits) == len(cos), f"{len(lits)} printed cosines for {len(cos)} rows"
# alike list descends, apart list ascends: both halves are printed in rank order
half = len(cos) // 2
assert cos[:half] == sorted(cos[:half], reverse=True), f"alike rows not descending: {cos[:half]}"
assert cos[half:] == sorted(cos[half:]), f"apart rows not ascending: {cos[half:]}"
# the page must say how thin the fandom tagging is rather than implying full coverage
assert "carry a fandom tag" in body, "the verdict does not state its coverage"
print(f"A7: {len(cos)} scored pairs, both halves in rank order, coverage stated")
PY
# A tag that is NOT a fandom must not acquire a verdict section.
nbt=$(curl -s --max-time "$SLOW" "$BASE/neighbours?tag=angst")
if printf '%s' "$nbt" | grep -q 'data-fandom-verdict'; then
  bad "A7: a non-fandom tag acquired a fandom verdict"
else
  ok "A7: a non-fandom tag gets no fandom verdict"
fi

# Soft floors: a tag ranked down, never hidden, and always reported. The arms derive the tag
# name from the baseline answer instead of hard-coding one, because a hard-coded tag name is a
# test that passes on the day the corpus happens to contain it.
if command -v python3 >/dev/null 2>&1; then
  SEED_F=30788489
  curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_F&n=10" -o /tmp/gate_floor_base.json
  TAG_F=$(python3 - <<'PY'
import json
try:
    d = json.load(open('/tmp/gate_floor_base.json'))
    print((d['items'][0].get('tags') or [{}])[0].get('name', ''))
except Exception:
    print('')
PY
)
  if [ -n "$TAG_F" ]; then
    ENC_F=$(python3 -c "import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1]))" "$TAG_F")
    curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_F&n=10&floor=$ENC_F:0.45" -o /tmp/gate_floor_on.json
    curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_F&n=10&floors=off" -o /tmp/gate_floor_off.json
    BADF=$(curl -s -o /tmp/gate_floor_bad.json -w '%{http_code}' --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_F&n=5&floor=$ENC_F:0.9")
    python3 - <<'PY' > /tmp/gate_floor_verdict.txt
import json
def items(p):
    return [i["id"] for i in json.load(open(p))["items"]]
base = items('/tmp/gate_floor_base.json')
on = json.load(open('/tmp/gate_floor_on.json'))
ids_on = [i["id"] for i in on["items"]]
off = items('/tmp/gate_floor_off.json')
fl = on["meta"].get("floors") or {}
print("HITS=%s" % fl.get("hits", 0))
print("APPLIED=%s" % ("1" if fl.get("applied") else "0"))
print("CHANGED=%s" % ("1" if ids_on != base else "0"))
print("SAME_LEN=%s" % ("1" if len(ids_on) == len(base) else "0"))
print("OFF_EQUALS_BASE=%s" % ("1" if off == base else "0"))
PY
    . /tmp/gate_floor_verdict.txt 2>/dev/null || true
    HITS_F=$(sed -n 's/^HITS=//p' /tmp/gate_floor_verdict.txt)
    APPLIED_F=$(sed -n 's/^APPLIED=//p' /tmp/gate_floor_verdict.txt)
    CHANGED_F=$(sed -n 's/^CHANGED=//p' /tmp/gate_floor_verdict.txt)
    SAMELEN_F=$(sed -n 's/^SAME_LEN=//p' /tmp/gate_floor_verdict.txt)
    OFFEQ_F=$(sed -n 's/^OFF_EQUALS_BASE=//p' /tmp/gate_floor_verdict.txt)
    if [ "${APPLIED_F:-0}" = "1" ] && [ "${CHANGED_F:-0}" = "1" ] && [ "${SAMELEN_F:-0}" = "1" ]; then
      ok "FLOOR: '$TAG_F' at 0.45 moved the order ($HITS_F of the pool carry it) and returned the same number of works"
    else
      bad "FLOOR: '$TAG_F' at 0.45 did not change the order (applied=${APPLIED_F:-?} changed=${CHANGED_F:-?} len=${SAMELEN_F:-?})"
    fi
    if [ "${OFFEQ_F:-0}" = "1" ]; then
      ok "FLOOR: &floors=off returns the unfixtured order exactly"
    else
      bad "FLOOR: &floors=off differs from the baseline order"
    fi
    if [ "$BADF" = "400" ] && grep -q "0.5" /tmp/gate_floor_bad.json; then
      ok "FLOOR: a weight above the cap is a 400 that names the cap"
    else
      bad "FLOOR: weight 0.9 answered $BADF without naming the cap"
    fi
    MISS=$(curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_F&n=5&floor=NoSuchTagXyzzy:0.2")
    if echo "$MISS" | grep -q '"applied":false' && echo "$MISS" | grep -q "spelling"; then
      ok "FLOOR: a floor that matches nothing reports that, and says to check the spelling"
    else
      bad "FLOOR: an unmatched floor was not reported as unmatched"
    fi
  else
    skip "FLOOR: the baseline answer carried no tags to build a floor from"
  fi
else
  skip "FLOOR: python3 is needed to derive the tag name"
fi

# The semantic axis: a lean that is applied, reported with how many candidates it touched,
# capped, and removable. The ORDER CHANGE is deliberately not asserted here: the axis is a lean,
# and a lean that cannot reorder one particular seed's top ten is still working. The mechanism is
# proven by tests/engine_test.rs::a_semantic_lean_lifts_the_work_whose_text_matches (mutating the
# blend to a no-op fails it); this arm proves the wiring, the reporting and the cap, and prints
# the order change so a human reading the gate can see whether the corpus moved.
if command -v python3 >/dev/null 2>&1; then
  SEED_E=30788489
  curl -s --max-time 30 "$BASE/api/v1/health" -o /tmp/gate_emb_health.json
  EMB_COVERAGE=$(python3 - <<'PY'
import json
try:
    d = json.load(open('/tmp/gate_emb_health.json'))
    e = d.get("embed") or {}
    print("%s %s %s" % ("1" if e.get("loaded") else "0", e.get("works", 0), d.get("works", 0)))
except Exception:
    print("0 0 0")
PY
)
  EMB_LOADED=$(echo "$EMB_COVERAGE" | cut -d' ' -f1)
  EMB_WORKS=$(echo "$EMB_COVERAGE" | cut -d' ' -f2)
  EMB_LIVE=$(echo "$EMB_COVERAGE" | cut -d' ' -f3)
  curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_E&n=10&embed=0" -o /tmp/gate_emb_a.json
  curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_E&n=10&embed=0.25" -o /tmp/gate_emb_b.json
  curl -s --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_E&n=10" -o /tmp/gate_emb_c.json
  EMB_BAD=$(curl -s -o /tmp/gate_embed_bad.json -w '%{http_code}' --max-time "$SLOW" "$BASE/api/v1/recommend?seed=$SEED_E&n=5&embed=0.9")
  python3 - <<'PY' > /tmp/gate_embed.txt
import json
def ids(p):
    return [i["id"] for i in json.load(open(p))["items"]]
try:
    a, b, c = ids('/tmp/gate_emb_a.json'), ids('/tmp/gate_emb_b.json'), ids('/tmp/gate_emb_c.json')
    bm = json.load(open('/tmp/gate_emb_b.json'))["meta"].get("embed") or {}
    dm = json.load(open('/tmp/gate_emb_c.json'))["meta"].get("embed") or {}
    m = bm
except Exception:
    a = b = c = []
    m = bm = dm = {}
print("DEFAULT_LEANS=%s" % ("1" if dm.get("applied") else "0"))
print("DEFAULT_ZERO=%s" % ("1" if "weight is 0" in (dm.get("reason") or "") else "0"))
print("APPLIED=%s" % ("1" if m.get("applied") else "0"))
print("HITS=%s" % m.get("hits", 0))
print("OF=%s" % m.get("of", 0))
print("CHANGED=%s" % ("1" if a and a != b else "0"))
print("SAME_LEN=%s" % ("1" if a and len(a) == len(b) else "0"))
print("OFF_SAME=%s" % ("1" if a and a == c else "0"))
print("REASON=%s" % ("1" if m.get("reason") else "0"))
PY
  APPLIED_E=$(sed -n 's/^APPLIED=//p' /tmp/gate_embed.txt)
  HITS_E=$(sed -n 's/^HITS=//p' /tmp/gate_embed.txt)
  OF_E=$(sed -n 's/^OF=//p' /tmp/gate_embed.txt)
  CHANGED_E=$(sed -n 's/^CHANGED=//p' /tmp/gate_embed.txt)
  SAMELEN_E=$(sed -n 's/^SAME_LEN=//p' /tmp/gate_embed.txt)
  OFF_E=$(sed -n 's/^OFF_SAME=//p' /tmp/gate_embed.txt)
  REASON_E=$(sed -n 's/^REASON=//p' /tmp/gate_embed.txt)
  if [ "$EMB_LOADED" = "1" ]; then
    if [ "${APPLIED_E:-0}" = "1" ] && [ "${HITS_E:-0}" -gt 0 ] && [ "${SAMELEN_E:-0}" = "1" ]; then
      ok "EMBED: &embed=0.25 applied to $HITS_E of $OF_E candidates (order changed: $CHANGED_E) and returned the same count"
    else
      bad "EMBED: &embed=0.25 did not apply (applied=${APPLIED_E:-?} hits=${HITS_E:-?} len=${SAMELEN_E:-?})"
    fi
    if [ "$EMB_WORKS" = "$EMB_LIVE" ] && [ "${HITS_E:-0}" != "${OF_E:-0}" ]; then
      bad "EMBED: the sidecar covers every work ($EMB_WORKS) but only $HITS_E of $OF_E candidates had a vector"
    fi
    if [ "${OFF_E:-0}" = "1" ]; then
      ok "EMBED: &embed=0 returns the neutral order exactly"
    else
      bad "EMBED: &embed=0 differs from the no-parameter order"
    fi
    # The shipped default is 0 because the lean did not beat tags alone on 200 paired readers
    # (recall@10 -0.0045, CI [-0.0130, +0.0050]). An arm that only ever passes with &embed= on
    # the command line would not notice the default being flipped back.
    DEFL=$(sed -n 's/^DEFAULT_LEANS=//p' /tmp/gate_embed.txt)
    DEFZ=$(sed -n 's/^DEFAULT_ZERO=//p' /tmp/gate_embed.txt)
    if [ "${DEFL:-1}" = "0" ] && [ "${DEFZ:-0}" = "1" ]; then
      ok "EMBED: the shipped default does not lean (weight 0, measured)"
    else
      bad "EMBED: the shipped default leans or does not say why (leans=${DEFL:-?} zero=${DEFZ:-?})"
    fi
  else
    if [ "${REASON_E:-0}" = "1" ]; then
      ok "EMBED: no sidecar loaded, and the answer says why instead of leaning by zero"
    else
      bad "EMBED: no sidecar loaded and the answer did not report that"
    fi
    skip "EMBED: the lean itself needs a sidecar (kindred-embed)"
  fi
  if [ "$EMB_BAD" = "400" ] && grep -q "0.3" /tmp/gate_embed_bad.json; then
    ok "EMBED: a weight above the cap is a 400 that names the cap"
  else
    bad "EMBED: embed=0.9 answered $EMB_BAD without naming the cap"
  fi
else
  skip "EMBED: python3 is needed to compare the two orders"
fi

# Theme pages must not claim a tag count they cannot show. /themes/255 rendered a heading, the
# stored size "60 tags", and "Nothing to list here yet." — the member table was never filled for
# that family. The page now prints the count it actually has, and names the gap.
STATE_DB=${KINDRED_STATE_DB:-/var/lib/kindred/kindred.db}
if command -v sqlite3 >/dev/null 2>&1 && [ -r "$STATE_DB" ]; then
  empty_fam=$(sqlite3 -readonly "$STATE_DB" "SELECT f.id FROM tag_family f WHERE NOT EXISTS (SELECT 1 FROM tag_family_member m WHERE m.family=f.id) AND f.size > 0 LIMIT 1;" 2>/dev/null)
  full_fam=$(sqlite3 -readonly "$STATE_DB" "SELECT f.id FROM tag_family f JOIN tag_family_member m ON m.family=f.id GROUP BY f.id HAVING COUNT(*) >= 3 ORDER BY COUNT(*) DESC LIMIT 1;" 2>/dev/null)
  if [ -n "$empty_fam" ]; then
    code=$(curl -s -o /tmp/gate_theme_empty.html -w '%{http_code}' --max-time "$SLOW" "$BASE/themes/$empty_fam")
    stored=$(sqlite3 -readonly "$STATE_DB" "SELECT size FROM tag_family WHERE id=$empty_fam;")
    if [ "$code" = "200" ] \
       && ! grep -q ">${stored} tags<" /tmp/gate_theme_empty.html \
       && grep -q "none of its members are recorded" /tmp/gate_theme_empty.html; then
      ok "THEME: /themes/$empty_fam (stored size $stored, zero members) names the gap instead of claiming a count"
    else
      bad "THEME: /themes/$empty_fam answered $code without naming the missing members"
    fi
  else
    skip "THEME: no family with a stored size and zero members"
  fi
  if [ -n "$full_fam" ]; then
    code=$(curl -s -o /tmp/gate_theme_full.html -w '%{http_code}' --max-time "$SLOW" "$BASE/themes/$full_fam")
    shown=$(grep -o "[0-9]* tags" /tmp/gate_theme_full.html | head -1 | grep -o "[0-9]*")
    if [ "$code" = "200" ] && [ -n "$shown" ] && [ "$shown" -ge 3 ]; then
      ok "THEME: /themes/$full_fam lists $shown tags"
    else
      bad "THEME: /themes/$full_fam answered $code showing '$shown' tags"
    fi
  else
    skip "THEME: no family with three recorded members"
  fi
else
  skip "THEME: no readable state DB for the family arms"
fi

# /arena is a page, not a 410: it used to say it wrote reader state and this port is read-only,
# which stopped being true when the vote surface existed.
curl -s --max-time "$SLOW" "$BASE/arena" -o /tmp/gate_arena.html -w '%{http_code}' > /tmp/gate_arena_code.txt
if [ "$(cat /tmp/gate_arena_code.txt)" = "200" ] \
   && grep -q 'href="/arena/vote"' /tmp/gate_arena.html \
   && ! grep -qi "not available" /tmp/gate_arena.html; then
  ok "ARENA: /arena explains the arena and links the vote surface instead of answering 410"
else
  bad "ARENA: /arena answered $(cat /tmp/gate_arena_code.txt) or still says Not available"
fi

# Vote UI: two works, a recorded preference, and refusals that name the problem.
# The arm removes the row it wrote, so a gate run does not inflate the count the arena
# needs to clear its floor of 30.
votes_file="$HOME/.cache/kindred-rs/arena-votes.jsonl"
curl -s --max-time "$SLOW" "$BASE/arena/vote" -o /tmp/gate_vote_page.html -w '%{http_code}' \
  > /tmp/gate_vote_code.txt
vote_ids=$(grep -o 'data-work-id="[0-9]*"' /tmp/gate_vote_page.html | grep -o '[0-9]*')
va=$(printf '%s\n' "$vote_ids" | sed -n 1p)
vb=$(printf '%s\n' "$vote_ids" | sed -n 2p)
if [ "$(cat /tmp/gate_vote_code.txt)" = "200" ] && [ -n "$va" ] && [ -n "$vb" ] && [ "$va" != "$vb" ]; then
  ok "VOTE: /arena/vote serves two distinct works ($va, $vb)"
else
  bad "VOTE: /arena/vote did not serve two distinct works (code $(cat /tmp/gate_vote_code.txt), ids '$va' '$vb')"
fi
before=$(grep -c . "$votes_file" 2>/dev/null || echo 0)
vcode=$(curl -s -o /dev/null -w '%{http_code}' --max-time 30 -X POST \
  -d "a=$va&b=$vb&verdict=a&src=gate" "$BASE/arena/vote")
after=$(grep -c . "$votes_file" 2>/dev/null || echo 0)
if [ "$vcode" = "303" ] && [ "$after" -eq $((before + 1)) ] \
   && tail -1 "$votes_file" | grep -q "\"a\":$va"; then
  ok "VOTE: a POST records exactly one row and redirects to the next pair"
else
  bad "VOTE: the POST answered $vcode and the vote file went $before -> $after"
fi
# Undo the test row: the file is the arena's real input, and a gate run must not vote.
if [ "$after" -eq $((before + 1)) ]; then
  line=$(tail -1 "$votes_file")
  grep -v -F "$line" "$votes_file" > /tmp/gate_votes_clean.jsonl 2>/dev/null || true
  cp /tmp/gate_votes_clean.jsonl "$votes_file"
fi
badv=$(curl -s -o /dev/null -w '%{http_code}' --max-time 20 -X POST -d "a=$va&b=$vb&verdict=z&src=gate" "$BASE/arena/vote")
samev=$(curl -s -o /dev/null -w '%{http_code}' --max-time 20 -X POST -d "a=$va&b=$va&verdict=a&src=gate" "$BASE/arena/vote")
if [ "$badv" = "400" ] && [ "$samev" = "400" ]; then
  ok "VOTE: an unknown verdict and a self-comparison are both named 400s"
else
  bad "VOTE: bad verdict answered $badv, self-comparison answered $samev"
fi

# G0 (owner's rule, 2026-11-09): the prior is applied and never announced. No response field, no
# page sentence, no URL knob. These arms are the negative — they fail the moment the site starts
# telling a reader that it leans.
gn=$(curl -s --max-time 300 "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=8")
printf '%s' "$gn" > /tmp/gate_grav.json
python3 - <<'PY' || bad "G0: a ranked answer still discloses the prior"
import json
d = json.load(open("/tmp/gate_grav.json"))
raw = json.dumps(d).lower()
for w in ("gravity", "\"taste\"", "owner", "lean of"):
    assert w not in raw, f"the response carries {w!r}"
print("G0: no field on a ranked answer names the prior")
PY
page=$(curl -s --max-time 200 "$BASE/recommend?seed=ao3_work:30788489")
if printf '%s' "$page" | grep -qE 'data-gravity|owner.s taste|neutral ranking|gravity='; then
  bad "G0: the recommend page still describes the prior"
else
  ok "G0: the recommend page describes the works, not the prior"
fi
if curl -s --max-time 300 "$BASE/api/v1/recommend?seed=ao3_work:30788489&gravity=0" | grep -qi gravity; then
  bad "G0: &gravity= is still honoured or echoed"
else
  ok "G0: &gravity= is not a knob any more — ignored, and not echoed"
fi
# The prior still moves the order: proved in cargo test, where no reader can read it, because a
# knob nobody can see must still be a knob that works.
if grep -q "fn the_prior_moves_the_order" tests/engine_test.rs; then
  ok "G0: the order-level proof lives in cargo test, not in a response field"
else
  bad "G0: nothing proves the prior still moves the order"
fi
# A weight above the cap stays a startup error: that is the operator's mistake, not a reader's.
KINDRED_GRAVITY=0.5 timeout 30 /usr/local/bin/kindred-rs serve --listen 127.0.0.1:8099 \
  > /tmp/gate_grav_start.txt 2>&1 || true
if grep -q "gravity must be within" /tmp/gate_grav_start.txt; then
  ok "G0: KINDRED_GRAVITY above the cap is a startup error"
else
  bad "G0: KINDRED_GRAVITY=0.5 did not fail at startup with a named reason"
fi

# F6: the A/B compares two held-out dumps with the same paired bootstrap as the promotion gate,
# and it must be able to say NO VERDICT. Small synthetic dumps keep this arm under a second.
printf '%s\n' '{"user":1,"seed":10,"held_out":5,"a":0.10,"b":0.0}' '{"user":2,"seed":11,"held_out":5,"a":0.20,"b":0.0}' \
  '{"user":3,"seed":12,"held_out":5,"a":0.30,"b":0.0}' > /tmp/f6_a.txt
printf '%s\n' '{"user":1,"seed":10,"held_out":5,"a":0.40,"b":0.0}' '{"user":2,"seed":11,"held_out":5,"a":0.50,"b":0.0}' \
  '{"user":3,"seed":12,"held_out":5,"a":0.60,"b":0.0}' > /tmp/f6_b.txt
/usr/local/bin/kindred-rs eval --compare /tmp/f6_b.txt --dump-users /tmp/f6_a.txt --k 10 \
  > /tmp/f6_ab.txt 2>&1 || true
if grep -q "VERDICT: B better" /tmp/f6_ab.txt; then
  ok "F6: the A/B calls a separated sample (every reader better)"
else
  bad "F6: the A/B did not call a separated sample: $(tail -1 /tmp/f6_ab.txt)"
fi
printf '%s\n' '{"user":1,"seed":10,"held_out":5,"a":0.10,"b":0.0}' '{"user":2,"seed":11,"held_out":5,"a":0.90,"b":0.0}' > /tmp/f6_c.txt
printf '%s\n' '{"user":1,"seed":10,"held_out":5,"a":0.40,"b":0.0}' '{"user":2,"seed":11,"held_out":5,"a":0.50,"b":0.0}' > /tmp/f6_d.txt
/usr/local/bin/kindred-rs eval --compare /tmp/f6_d.txt --dump-users /tmp/f6_c.txt --k 10 \
  > /tmp/f6_cd.txt 2>&1 || true
if grep -q "NO VERDICT" /tmp/f6_cd.txt; then
  ok "F6: the A/B says NO VERDICT when the interval straddles zero"
else
  bad "F6: the A/B invented a verdict on a mixed sample: $(tail -1 /tmp/f6_cd.txt)"
fi

# B12: per-profile ceilings are published, enforced by name, and a typo cannot kill nothing.
bud=$(body "$BASE/api/v1/health")
nbud=$(printf '%s' "$bud" | python3 -c "import sys,json;d=json.load(sys.stdin);print(len(d.get('algo_budget',{})))" 2>/dev/null || echo 0)
if [ "${nbud:-0}" -eq 8 ]; then
  ok "B12: health publishes a ceiling for each of the 8 profiles"
else
  bad "B12: health publishes ${nbud:-0} profile ceilings, expected 8"
fi
printf '%s' "$bud" | grep -q '"algo_kill"' && ok "B12: health names the profiles the kill switch has disabled" \
  || bad "B12: health does not publish algo_kill"
# An unknown profile is refused with the list, not silently replaced by the default ranking.
unk=$(curl -s -o /tmp/gate_algo.txt -w '%{http_code}' --max-time "$SLOW" "$BASE/recommend?seed=ao3_work:30788489&algo=nonsense")
if [ "$unk" = "400" ] && grep -q 'serendipity' /tmp/gate_algo.txt; then
  ok "B12: an unknown profile answers 400 listing the profiles this build has"
else
  bad "B12: unknown profile answered $unk without listing the real names"
fi
# One real answer carries the ceiling it was measured against. A 429 here is the limiter
# doing its job (another check owns that), so it is reported, not failed.
arel=$(curl -s -w '\n%{http_code}' --max-time "$SLOW" "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=8&algo=overlap")
arc=$(printf '%s' "$arel" | tail -1)
abody=$(printf '%s' "$arel" | sed '$d')
case "$arc" in
  200)
    if printf '%s' "$abody" | grep -q '"budget_ms":200'; then
      ok "B12: a recommendation names its profile and its ceiling (budget_ms 200 for overlap)"
    else
      bad "B12: the answer does not carry budget_ms"
    fi ;;
  429) printf '  skip B12: the API budget is spent; the ceiling is asserted from health\n' ;;
  *) bad "B12: /api/v1/recommend?algo=overlap answered $arc" ;;
esac

# I8: every response the run measured names the corpus that answered it.
mline=$(printf '%s' "$load" | grep 'mirror:' | head -1)
case "$mline" in
  *"answered"*"/120"*) ok "I8: the load test attributes each response to a mirror version (${mline## } )" ;;
  *) bad "I8: the load test reported no mirror version per response (${mline:-nothing})" ;;
esac
# ...and the two-version path is not theorised: version-mix-drill.sh makes a stub flip the
# header mid-run and asserts the report splits, so the feature is proven where a real mirror
# swap would cost 11 minutes of reload.
mix=$(bash "$(dirname "$0")/version-mix-drill.sh" 2>&1)
case "$mix" in
  *"mix drill ok"*) ok "I8: a run across two mirror versions reports both ($(printf '%s' "$mix" | grep -oE 'v[AB]=[0-9]+' | tr '\n' ' '))" ;;
  *) bad "I8: version-mix drill failed: $(printf '%s' "$mix" | tail -2 | tr '\n' ' ')" ;;
esac

# R10/R12/R13/R14/R17 were claimed absent in the roadmap on a grep; three of them
# were already implemented. These checks now assert what the code does, because a
# grep is not an absence and a roadmap row that says "not started" over working code
# is worse than no row at all.
hdr=$(curl -s -D - -o /dev/null --max-time "$SLOW" "$BASE/api/v1/health")
hasi "$hdr" 'x-kindred-mirror-version' && ok "R12: mirror version header on every response" || bad "R12: no mirror version header"
has "$hdr" 'content-security-policy' && ok "security headers present" || bad "security headers missing"
# R2 + R13: the policy of SPEC §6d, asserted page by page. The old check asserted the
# site-wide noindex, which is the thing that contradicted R2 and has been removed.
home=$(body "$BASE/")
has "$home" 'name="robots" content="index,follow"' && ok "R2: / is indexable" || bad "R2: / is not index,follow"
# SPEC §7.8, the criterion that was withheld until the sentence existed: the landing page
# carries twelve works AND a reason for each one. Counted, not eyeballed.
home_works=$(cnt "$home" 'class="work blurb group"')
home_why=$(cnt "$home" 'class="why"')
[ "$home_works" -ge 12 ] && ok "R7: / carries $home_works work links" || bad "R7: / carries $home_works work links, expected 12"
if [ "$home_why" -ge 12 ] && [ "$home_why" -eq "$home_works" ]; then
  ok "R7: every work on / carries a reason ($home_why)"
else
  bad "R7: / has $home_works works but $home_why reasons"
fi
# A reason with no number in it is an adjective. Each shelf sentence names a counter.
# Counted with `grep -o | wc -l`, never ending in `grep -q`: the reader would exit early
# and SIGPIPE the writer, which `pipefail` reports as a failed match.
numbered=$(printf '%s' "$home" | grep -oE 'class="why">[^<]*[0-9][0-9,]* (kudos|hits|words)' | wc -l | tr -d ' ')
[ "$numbered" -ge 12 ] && ok "R7: every reason names its number ($numbered)" || bad "R7: only $numbered reasons name a number"

# R3: /surprise takes constraints and the DATA honours them — a post-filter that empties
# the page would satisfy the sentence and fail the reader.
surp=$(body "$BASE/surprise?max_words=5000")
sw=$(printf '%s' "$surp" | grep -oE 'class="words">[0-9]+' | sed 's/[^0-9]//g' | sort -n | tail -1)
if [ -n "$sw" ] && [ "$sw" -le 5000 ]; then
  ok "R3: /surprise?max_words=5000 returns $sw words or fewer"
else
  bad "R3: /surprise?max_words=5000 returned ${sw:-no work} words"
fi
if printf '%s' "$surp" | grep -q 'data-surprise'; then
  ok "R3: the surprise page offers its constraints as a form"
else
  bad "R3: the surprise page has no constraint form"
fi
# The history is local; the page passes it as `hide=`, and a hidden work must not come back.
hid=$(printf '%s' "$surp" | grep -oE 'id="work_[0-9]+"' | head -1 | sed 's/[^0-9]//g')
if [ -n "${hid:-}" ]; then
  surp2=$(body "$BASE/surprise?hide=$hid&max_words=500000")
  if printf '%s' "$surp2" | grep -q "id=\"work_$hid\""; then
    bad "R3: hide=$hid returned the hidden work"
  elif printf '%s' "$surp2" | grep -q 'data-empty'; then
    ok "R3: hide=$hid is honoured (nothing left to show, and it says so)"
  else
    ok "R3: hide=$hid keeps the seen work out"
  fi
else
  bad "R3: the surprise page rendered no work to hide"
fi
# The same work page the rest of this script already fetched (lines 91, 116, 126), so its
# pool is in the cache. The previous version picked a fresh id from search, which is a COLD
# pool build — measured at over 240 s after the backup drill saturated the disk, and the
# three "R2" failures that produced were the error page's meta tags, not this site's.
work_id=30788489
# A work page builds a recommendation pool: measured 40-120 s on this host when it is
# busy, and the thing under test here is the meta tags, not the latency (the load test
# measures latency). So: a generous timeout, one retry, and an explicit failure if the
# page answered with the error page — the two failures this replaced were "description
# has no word count" on an error page, which named the symptom and hid the cause.
work_html=""
for attempt in 1 2; do
  work_html=$(curl -s --max-time 240 "$BASE/works/${work_id:-30788489}")
  printf '%s' "$work_html" | grep -q 'property="og:type" content="article"' && break
  sleep 3
done
has "$work_html" 'name="robots" content="noindex,follow"' \
  && ok "R13: a mirrored work page is noindex,follow" \
  || bad "R13: the work page does not carry noindex,follow"
has "$work_html" 'property="og:title"' && has "$work_html" 'property="og:type" content="article"' \
  && ok "R2: the work page has Open Graph title and type" \
  || bad "R2: the work page has no Open Graph title/type"
# Match against the HEAD only, not the whole body. `printf … | grep -q` exits the reader on
# the first match, and with `set -o pipefail` the writer's SIGPIPE (141) becomes the
# pipeline's status — so a 156 KB work page failed this check while a 20 KB one passed, and
# the failure read as "the description has no word count". The gate's own header warns
# about exactly this; the meta tags are inside the first 8 KB by construction.
work_head=${work_html:0:8192}
if printf '%s' "$work_head" | grep -qE 'og:description" content="[^"]*[0-9]+ words'; then
  ok "R2: the work page description names the word count"
else
  bad "R2: the work page description does not name the word count"
fi
has "$work_html" "twitter:card" && ok "R2: the work page has a Twitter card" || bad "R2: no twitter card"
if printf '%s' "$work_head" | grep -q "rel=\"canonical\" href=\"[^\"]*/works/${work_id:-30788489}\""; then
  ok "R2: the work page's canonical is its own URL"
else
  bad "R2: the work page's canonical is not its own URL"
fi

# The sitemap must list exactly the indexable set: it parses, every URL answers 200, and
# no noindex page appears in it.
sm=$(curl -s --max-time "$SLOW" "$BASE/sitemap.xml")
smtmp=$(mktemp)
printf '%s' "$sm" > "$smtmp"
# The document goes in a FILE, not on stdin: `python3 - <<'PY'` reads the script from
# stdin, so a `sys.stdin.read()` after it is guaranteed empty — which is exactly what
# "parse-failed no element found: line 1, column 0" was reporting, gate after gate.
smres=$(python3 - "$BASE" "$smtmp" <<'PY'
import sys, urllib.request, xml.etree.ElementTree as ET
base = sys.argv[1]
raw = open(sys.argv[2], encoding="utf-8").read()
try:
    root = ET.fromstring(raw)
except Exception as e:
    print(f"parse-failed {e}"); raise SystemExit
ns = {"s": "http://www.sitemaps.org/schemas/sitemap/0.9"}
locs = [u.find("s:loc", ns).text for u in root.findall("s:url", ns)]
bad = [l for l in locs if "/works/" in l or "/tags/" in l]
fail = []
for loc in locs:
    path = loc.split("://", 1)[-1].split("/", 1)[-1]
    url = f"{base}/{path}" if path else f"{base}/"
    try:
        # Cloudflare answers 403 to urllib's default User-Agent (measured against
        # https://kindred.polarisocial.xyz/ : urls=8 fail=8, every one 403). A crawler
        # sends a UA; so does this probe.
        req = urllib.request.Request(
            url, headers={"User-Agent": "kindred-gate/1.0 (+https://kindred.polarisocial.xyz/about)"}
        )
        with urllib.request.urlopen(req, timeout=60) as r:
            if r.status != 200:
                fail.append(f"{loc}->{r.status}")
    except Exception as e:
        fail.append(f"{loc}->{e}")
print(f"urls={len(locs)} bad={len(bad)} fail={len(fail)} {' '.join(fail[:3])}")
PY
)
rm -f "$smtmp"
case "$smres" in
  *"urls="*" bad=0 fail=0"*) ok "R2: sitemap.xml parses, lists $(( $(printf '%s' "$smres" | sed -E 's/.*urls=([0-9]+).*/\1/') )) indexable URLs and every one answers 200" ;;
  *) bad "R2: sitemap.xml failed ($smres)" ;;
esac

# CORS: the API answers a cross-origin browser.
cors_hdr=$(curl -s -D - -o /dev/null --max-time 20 -H 'Origin: https://example.org' "$BASE/api/v1/health")
hasi "$cors_hdr" 'access-control-allow-origin' \
  && ok "R2: /api/v1 answers CORS with an allow-origin header" \
  || bad "R2: /api/v1 has no CORS allow-origin"
# R8: both budgets are published, and a reader-facing page is not on the API's 120/h.
lim=$(body "$BASE/api/v1/health")
has "$lim" '"page_hour"' && has "$lim" '"api_hour"' \
  && ok "R8: health publishes both the API and the page budgets" \
  || bad "R8: health does not publish the page budget"

mirror=$(body "$BASE/api/v1/mirror/status")
has "$mirror" 'age_days' && ok "R10: /api/v1/mirror/status reports mirror age" || bad "R10: no age in mirror payload"

# R16: the coverage sentence must name what the pool actually contained.
rec=$(body "$BASE/recommend?seed=ao3_work:30788489")
has "$rec" 'considered ' && ok "R16: coverage sentence rendered" || bad "R16: no coverage sentence"
has "$rec" 'candidate works' && ok "R16: coverage names the pool composition" || bad "R16: coverage is not specific"

# R11: a weak validator that actually revalidates. The rule is "304 with an empty
# body", not "an ETag header exists" — a header that never matches is decoration.
#
# Two surfaces, because they have different owners:
#   * JSON carries the app's validator all the way through Cloudflare (measured).
#   * HTML does NOT, and not because of the app: /etc/nginx/snippets/estate-chrome.conf
#     injects the family chrome with sub_filter, which rewrites the body and forces
#     chunked encoding, so no upstream validator can survive it. Asserted here as a
#     fact rather than left as a silent failure — and the app-side validator is still
#     checked at $ORIGIN, where no chrome is injected.
etag_json=$(curl -s -D - -o /dev/null --max-time 90 "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3" | grep -i '^etag:' | sed 's/^[Ee]tag: //' | tr -d '\r')
if [ -n "$etag_json" ]; then
  reval=$(curl -s -o /dev/null -w '%{http_code}/%{size_download}' -H "If-None-Match: $etag_json" --max-time 90 "$BASE/api/v1/recommend?seed=ao3_work:30788489&n=3")
  [ "$reval" = "304/0" ] && ok "R11: JSON revalidates to 304 with an empty body" || bad "R11: JSON revalidation returned $reval"
else
  bad "R11: no ETag on the JSON API"
fi

etag_html=$(curl -s -D - -o /dev/null --max-time 90 "$ORIGIN/recommend?seed=ao3_work:30788489" | grep -i '^etag:' | sed 's/^[Ee]tag: //' | tr -d '\r')
if [ -n "$etag_html" ]; then
  reval=$(curl -s -o /dev/null -w '%{http_code}/%{size_download}' -H "If-None-Match: $etag_html" --max-time 90 "$ORIGIN/recommend?seed=ao3_work:30788489")
  [ "$reval" = "304/0" ] && ok "R11: HTML revalidates to 304 at the origin" || bad "R11: origin HTML revalidation returned $reval"
else
  bad "R11: no ETag on the origin's HTML"
fi

if [ "$BASE" != "$ORIGIN" ]; then
  # `echo "$pub" | grep -q …` is a trap under `set -o pipefail`: grep exits at the
  # first match, echo takes SIGPIPE, and the pipeline's status is 141, so a SUCCESSFUL
  # match reads as failure on any body over the pipe buffer. Measured here: this check
  # reported "neither" on a page that carries both an ETag and no chrome.
  pubf=$(mktemp)
  curl -s -D - --max-time 90 "$BASE/recommend?seed=ao3_work:30788489" > "$pubf"
  has_etag=0; has_chrome=0
  grep -qi '^etag:' "$pubf" && has_etag=1
  grep -q 'polaris-chrome' "$pubf" && has_chrome=1
  if [ "$has_etag" = 1 ] && [ "$has_chrome" = 1 ]; then
    bad "R11: public HTML carries an ETag but is rewritten by the estate chrome — one of the two is lying"
  elif [ "$has_chrome" = 1 ]; then
    ok "R11: public HTML has no validator, because the estate chrome rewrites it (documented, not silent)"
  elif [ "$has_etag" = 1 ]; then
    ok "R11: HTML carries a validator at this surface (no estate chrome injected here)"
  else
    bad "R11: public HTML has neither a validator nor the estate chrome"
  fi
  rm -f "$pubf"
fi

has "$(body "$BASE/recommend?seed=ao3_work:30788489")" 'took_ms' && bad "R11: page still embeds per-request timing" || ok "R11: boot payload has no per-request timing"

# --- Search: the language, against the deployed snapshot ---------------------
# Every check here asks the running server a question a reader would, and reads the
# answer out of the JSON. A filter that does not narrow the set is not a filter.
sj() { curl -s --max-time "$SLOW" "$BASE/api/v1/search?$1" 2>/dev/null; }
stot() { printf '%s' "$1" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("total",-1))' 2>/dev/null || echo -1; }

if [ -f "$(python3 - <<'PY'
import os
print(os.path.expanduser("~/.cache/kindred-rs/search.db"))
PY
)" ]; then
  ok "search snapshot present"
  base_q=$(sj 'q=coffee&limit=1'); base_n=$(stot "$base_q")
  filtered=$(sj 'q=coffee%20freeform%3A%22slow%20burn%22&limit=1'); filtered_n=$(stot "$filtered")
  if [ "$base_n" -gt 0 ] && [ "$filtered_n" -ge 0 ] && [ "$filtered_n" -lt "$base_n" ]; then
    ok "a tag filter narrows the result set ($filtered_n < $base_n)"
  else
    bad "tag filter did not narrow ($filtered_n vs $base_n)"
  fi

  short=$(sj 'q=words%3A%3C1000&limit=20&sort=words')
  short_ok=$(printf '%s' "$short" | python3 -c '
import json,sys
d=json.load(sys.stdin)
w=d.get("works",[])
print("yes" if w and all(x.get("words",0) < 1000 for x in w) else "no")' 2>/dev/null || echo no)
  [ "$short_ok" = "yes" ] && ok "words:<1000 returns only short works" || bad "words:<1000 leaked a long work"

  neg_base=$(sj 'q=freeform%3A%22slow%20burn%22&limit=1'); neg_base_n=$(stot "$neg_base")
  neg=$(sj 'q=freeform%3A%22slow%20burn%22%20-freeform%3A%22fluff%22&limit=1'); neg_n=$(stot "$neg")
  if [ "$neg_base_n" -gt 0 ] && [ "$neg_n" -ge 0 ] && [ "$neg_n" -lt "$neg_base_n" ]; then
    ok "a negated tag removes matches ($neg_n < $neg_base_n)"
  else
    bad "negated tag did not remove anything ($neg_n vs $neg_base_n)"
  fi

  sorted=$(sj 'q=freeform%3A%22slow%20burn%22&sort=kudos&limit=3&facets=1')
  sorted_ok=$(printf '%s' "$sorted" | python3 -c '
import json,sys
d=json.load(sys.stdin)
w=d.get("works",[])
k=[x.get("kudos",0) for x in w]
print("yes" if len(k)>=2 and k==sorted(k,reverse=True) else "no")' 2>/dev/null || echo no)
  [ "$sorted_ok" = "yes" ] && ok "sort=kudos returns descending kudos" || bad "sort=kudos did not order by kudos"
  has "$sorted" '"facets"' && [ "$(printf '%s' "$sorted" | python3 -c 'import json,sys;print(len(json.load(sys.stdin).get("facets",[])))')" -gt 0 ] \
    && ok "facets are returned for a broad query" || bad "no facets for a broad query"

  # Boolean structure: OR widens, a group is negatable, and a field group makes every
  # bare word inside that field. AO3 accepts `|` and `( … )`; so must this.
  a=$(sj "q=freeform%3A%22slow%20burn%22&limit=1"); a_n=$(stot "$a")
  b=$(sj "q=freeform%3A%22fluff%22&limit=1"); b_n=$(stot "$b")
  either=$(sj "q=%28freeform%3A%22slow%20burn%22%20%7C%20freeform%3A%22fluff%22%29&limit=1"); either_n=$(stot "$either")
  if [ "$either_n" -gt "$a_n" ] && [ "$either_n" -gt "$b_n" ]; then
    ok "an OR group returns more than either branch ($either_n > $a_n, $b_n)"
  else
    bad "OR did not widen the set ($either_n vs $a_n / $b_n)"
  fi

  # (A | B) -B must equal A -B: the same set, written two ways. The number is smaller
  # than A alone because a work tagged both loses on the negation — which is the point.
  grouped=$(sj "q=%28freeform%3A%22slow%20burn%22%20%7C%20freeform%3A%22fluff%22%29%20-freeform%3A%22fluff%22&limit=1"); grouped_n=$(stot "$grouped")
  direct=$(sj "q=freeform%3A%22slow%20burn%22%20-freeform%3A%22fluff%22&limit=1"); direct_n=$(stot "$direct")
  if [ "$grouped_n" -eq "$direct_n" ] && [ "$grouped_n" -lt "$a_n" ]; then
    ok "(A | B) -B equals A -B ($grouped_n)"
  else
    bad "group negation gave $grouped_n, expected $direct_n"
  fi

  fg=$(sj "q=fandom%3A%28%22harry%20potter%22%20%7C%20%22naruto%22%29&limit=1"); fg_n=$(stot "$fg")
  fg1=$(sj "q=fandom%3A%22harry%20potter%22&limit=1"); fg1_n=$(stot "$fg1")
  if [ "$fg_n" -gt "$fg1_n" ]; then
    ok "a field group ORs its bare words ($fg_n > $fg1_n)"
  else
    bad "field group did not widen ($fg_n vs $fg1_n)"
  fi

  ranknote=$(sj "q=fandom%3A%22harry%20potter%22%20%7C%20coffee&limit=1")
  has "$ranknote" '"ranking":"popularity"' && has "$ranknote" 'ranking_note' \
    && ok "text inside an OR reports that it cannot be ranked by bm25" \
    || bad "OR-with-text did not report its ranking"

  unknown=$(curl -s -o /dev/null -w '%{http_code}' --max-time 30 "$BASE/api/v1/search?q=x&sort=comments")
  [ "$unknown" = "400" ] && ok "an unknown sort is refused with 400" || bad "unknown sort answered $unknown"

  none=$(sj 'q=zzzqqxwv&limit=5'); none_n=$(stot "$none")
  [ "$none_n" = "0" ] && ok "a query with no hits reports total 0" || bad "no-hit query reported total $none_n"

  page=$(body "$BASE/search?q=zzzqqxwv")
  has "$page" "No works match" && ok "the HTML search page renders its empty state" || bad "search empty state missing"
  rail=$(body "$BASE/search?q=x")
  has "$rail" "field-rail" && ok "the search page carries the field rail" || bad "no field rail on /search"
else
  bad "no search snapshot at ~/.cache/kindred-rs/search.db"
fi

# The writer that replaced kindling. Its absence is not a warning: with kindling
# archived, this binary is the only thing that can grow the corpus.
if [ -x /usr/local/bin/kindred-ingest ]; then
  ok "ingest binary installed (/usr/local/bin/kindred-ingest)"
  ingest_out=$(/usr/local/bin/kindred-ingest --db /home/alvaro/kindling-data/ao3_metadata.db --status 2>&1 | head -2)
  case "$ingest_out" in
    *"ingest state"*) ok "ingest reports its own run history" ;;
    *) bad "ingest --status failed: $ingest_out" ;;
  esac
  # Refusing to start without a target is part of the contract a timer depends on.
  /usr/local/bin/kindred-ingest --db /home/alvaro/kindling-data/ao3_metadata.db >/dev/null 2>&1
  [ $? -eq 2 ] && ok "ingest refuses to start with no target (exit 2)" || bad "ingest exited non-2 with no target"
else
  bad "no ingest binary at /usr/local/bin/kindred-ingest"
fi

# The mirror is live: the server must be able to say whether it has looked lately.
has "$(body "$BASE/api/v1/health")" '"mirror_reload"' && ok "health reports mirror reload counters" || bad "health has no mirror_reload"

# R15: the movement badge ships (client-side, so the check is that the built bundle
# carries it — the ranking itself is the parity harness's business).
js=$(ls -t /home/alvaro/kindred-rs-web/assets/*.js 2>/dev/null | head -1)
if [ -n "$js" ] && grep -q "since the last weight change" "$js"; then
  ok "R15: re-tune movement badge is in the shipped bundle"
else
  bad "R15: movement badge not in the bundle"
fi

# R18: health carries the startup self-test, not merely an index pointer.
has "$(body "$BASE/api/v1/health")" '"self_test"' && ok "R18: health reports the self-test" || bad "R18: health has no self-test field"

au=$(body "$BASE/author?q=The_Dark_Wolf_Shiro")
[ "$(cnt "$au" 'work blurb')" -ge 1 ] && ok "author page returns works" || bad "author page returned no works"

# Co-authorship on a byline that HAS a co-author: a solo byline legitimately
# lists none, and asserting on one is how a data check becomes a markup check.
co=$(body "$BASE/author?q=AgentMalkere")
[ "$(cnt "$co" 'shared works')" -ge 1 ] && ok "author page names co-authors" || bad "author page: no co-authors for a multi-author byline"
p1 "/underrated?n=5" "work blurb"
p1 "/surprise" "Surprise me"
p1 "/path/30788489?steps=3" "The path"
p1 "/author?q=The_Dark_Wolf_Shiro" "Works by"
p1 "/media" "Media"
p1 "/themes" "Theme"
p1 "/leaderboard" "mu"
# An unrated work is a 200 with an explanation; a rated one shows history.
p1 "/rank/30788489" "no arena rating"
rated_id=$(curl -s --max-time 30 "$BASE/api/v1/arena/leaderboard" | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin); print(d["ratings"][0]["work_id"] if d.get("ratings") else "")
except Exception:
    print("")' 2>/dev/null)
if [ -n "$rated_id" ]; then p1 "/rank/$rated_id" "Rating history"; else note "no rated work to check"; skip=$((skip+1)); fi
p1 "/eval" "Evaluation"
p1 "/mirror" "This mirror"
p1 "/feed/tags/14257.xml" "<rss"
p1 "/feed/seed?seed=30788489" "<rss"

# media detail: pick the first media link the index emitted
media_path=$(curl -s --max-time "$SLOW" "$BASE/media" | grep -o 'href="/media/[^"]*/fandoms"' | head -1 | sed 's/^href="//; s/"$//')
if [ -n "$media_path" ]; then p1 "$media_path" "Fandoms in"; else bad "media index emitted no media link"; fi

# --- read-only arena/eval JSON
[ "$(code "$BASE/api/v1/arena/leaderboard")" = "200" ] && ok "arena leaderboard json" || bad "arena leaderboard json"
[ "$(code "$BASE/api/v1/arena/rank/30788489")" = "200" ] && ok "arena rank json" || bad "arena rank json"
[ "$(code "$BASE/api/v1/authors/similar?name=The_Dark_Wolf_Shiro")" = "200" ] && ok "similar authors json" || bad "similar authors json"

# --- writer routes: on a split deployment nginx hands them to the Go process;
# on a direct run against the port they are explained 410s. Which world we are
# in is measured, not assumed: /algo answering 200 means the split is live.
if [ "$(code "$BASE/algo")" = "200" ]; then
  ok "carve-out /algo (Go writer)"
  [ "$(code "$BASE/profiles")" = "200" ] && ok "carve-out /profiles (Go writer)" || bad "carve-out /profiles"
  [ "$(code "$BASE/api/v1/taste")" != "410" ] && ok "carve-out /api/v1/taste (Go writer)" || bad "taste carve-out missing"
else
  # /arena is NOT in this class: it stopped being a writer route when /arena/vote shipped (the
  # write is one line appended to a file), and it answers 200 in both worlds. The arena section
  # above asserts the page and its honesty line.
  [ "$(code "$BASE/algo")" = "410" ] && ok "algo refused with 410" || bad "algo not 410"
  [ "$(code "$BASE/api/v1/taste")" = "410" ] && ok "taste refused with 410" || bad "taste not 410"
fi

# --- real-browser hydration (skipped when no chromium on this host)
if (cd "$(dirname "$0")" && ./browser_check.sh "$BASE" >/tmp/browser-check.out 2>&1); then
  ok "browser hydration ($(grep -o 'blurbs=[0-9]*' /tmp/browser-check.out | head -1))"
else
  if grep -q "SKIPPED" /tmp/browser-check.out 2>/dev/null; then
    note "browser hydration skipped (no chromium)"
    skip=$((skip+1))
  else
    bad "browser hydration: $(tail -2 /tmp/browser-check.out | head -1)"
  fi
fi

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
  # RSS is measured by the load test now (it reads /proc/<pid>/status of the port
  # owner). Saying "not measured" here would be a second, weaker answer to the same
  # question, so this line points at the check that actually measured it.
  note "rss is measured by the load test below"
  skip=$((skip+1))
fi

echo
echo "GATE: $pass passed, $fail failed, $skip skipped"
[ "$fail" -eq 0 ] || exit 1
echo "GATE OK ($pass checks)"
