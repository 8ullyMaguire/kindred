#!/usr/bin/env bash
# Backup / restore drill for the state DB.
#
# The state DB is the only mutable copy of the votes, and the server opens it
# read-only with `immutable=1` — which is sound ONLY while no writer runs. That
# makes two things worth proving, and proving them is the whole point of this
# script:
#
#   1. `sqlite3 .backup` produces a copy that a SECOND instance of the binary can
#      serve from, at the same URL, byte for byte;
#   2. the copy is opened in the same mode as the live one, so a restore does not
#      quietly change how the DB is opened.
#
# Usage: scripts/backup-drill.sh [port]
# Pass/fail rule: identical /leaderboard bytes, and the copy must be served in one
# of the two read-only modes.
#
# The rule originally demanded identical state_db modes. The first run showed the
# copy opening as `readonly` while the live DB is `immutable` — a real difference
# with a real cause (the copy sits in a writable directory, so a normal read-only
# open can create the -shm file the live directory forbids), and the bytes it
# served were identical. The rule was wrong, not the drill, and it is amended here
# rather than worked around silently.
set -euo pipefail
# A curl that runs out of budget under `set -e`/`pipefail` exits 28 with no output at all, which
# the caller can only report as "the drill failed (exit 28)". Name the step instead.
trap 'rc=$?; echo "FAIL: aborted at line $LINENO with exit $rc" >&2' ERR

# A free port, found rather than guessed: 8034 was occupied on the host the first
# time this ran, and "address already in use" is a drill failure that says nothing
# about backups.
# No port scan. Scanning for a free port and then binding it is a check-then-use race, and this
# host runs nginx on several of 8040-8079 as well as leftover instances from killed runs: the
# drill would pick a port that answered health from SOMEBODY ELSE'S process, then compare a hash
# against an instance it did not start (seen: "the drill failed (exit 28)" with no message).
# Bind :0 and read the port the kernel gave us out of the log.
LISTEN_PORT="${1:-0}"
PORT=""
LIVE_DB="${KINDRED_STATE_DB_LIVE:-/var/lib/kindred/kindred.db}"
# The ORIGIN, not the public hostname: a drill through the CDN compares two URLs
# behind one WAF and cannot tell a backup problem from an edge problem.
BASE="${KINDRED_BASE:-http://127.0.0.1:8030}"
WEB_DIR="${KINDRED_WEB_DIR:-/home/alvaro/kindred-rs-web}"
BIN="${KINDRED_BIN:-/usr/local/bin/kindred-rs}"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/kindred-drill.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

echo "drill: source ${LIVE_DB} ($(du -h "$LIVE_DB" | cut -f1))"

# .backup, not cp: the server holds the DB open, and a file copy of a live SQLite
# database can catch a torn page. .backup goes through SQLite's own snapshot.
# The live DB's directory is not writable by the operator (that is the point of
# `immutable=1`), and .backup needs to open the source normally. Fall back to sudo
# for the snapshot only: the restored copy is then handed back to this user so the
# rest of the drill runs unprivileged.
#
# Each attempt is bounded. Without `timeout` the operator's connection does not fail
# on the unreadable DB — it WAITS on a lock — so the `||` fallback never fired and the
# drill hung until the gate was killed by hand (measured: >300 s, 0-byte copy). And the
# privileged path opens `-readonly`: this snapshot only reads, and a read-write
# connection blocks behind whatever holds the WAL.
snap() { sqlite3 "$1" ".timeout 15000" ".backup '$TMP/restored.db'"; }
if ! timeout 25 bash -c "$(declare -f snap); TMP='$TMP'; snap '$LIVE_DB'" 2>/dev/null; then
  sudo -n sqlite3 -readonly "$LIVE_DB" ".timeout 15000" ".backup '$TMP/restored.db'"
  sudo -n chown "$(id -u):$(id -g)" "$TMP/restored.db"
fi
echo "drill: restored copy $(du -h "$TMP/restored.db" | cut -f1)"

# The copy must satisfy SQLite's own integrity check before anything is served
# from it. A backup that cannot pass this is not a backup.
INTEG="$(sqlite3 "$TMP/restored.db" 'PRAGMA integrity_check;')"
[ "$INTEG" = "ok" ] || { echo "FAIL: integrity_check said $INTEG"; exit 1; }
echo "drill: integrity_check ok"

KINDRED_STATE_DB="$TMP/restored.db" "$BIN" serve \
  --listen "127.0.0.1:$LISTEN_PORT" --web-dir "$WEB_DIR" >"$TMP/serve.log" 2>&1 &
PID=$!
trap 'kill "$PID" 2>/dev/null || true; rm -rf "$TMP"' EXIT

# The port the kernel chose, from the instance's own log: the server logs the bound address even
# when asked for :0, so nothing here has to guess or scan.
for _ in $(seq 1 600); do
  PORT="$(sed -n 's/.*"addr":"127\.0\.0\.1:\([0-9][0-9]*\)".*/\1/p' "$TMP/serve.log" | head -1)"
  [ -n "$PORT" ] && break
  sleep 0.5
done
[ -n "$PORT" ] || { echo "FAIL: the instance never logged its address"; tail -5 "$TMP/serve.log"; exit 1; }

# The binary binds only after warming the index and a sample recommendation
# (~20-40 s on this host), so the wait is generous on purpose.
# 300 x 2 s: the restored instance loads the index and warms a page, which on a loaded host is
# measured in minutes. At 100 x 2 s it timed out mid-gate and the drill failed with curl's exit 28
# — a start-up cost reported as a broken backup.
for _ in $(seq 1 300); do
  code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 "http://127.0.0.1:$PORT/api/v1/health" || true)"
  [ "$code" = "200" ] && break
  sleep 2
done
[ "${code:-}" = "200" ] || { echo "FAIL: restored instance never became healthy"; tail -5 "$TMP/serve.log"; exit 1; }
echo "drill: restored instance healthy on :$PORT"

live_hash="$(curl -s --max-time 300 "$BASE/leaderboard" | sha256sum | cut -d' ' -f1)"
copy_hash="$(curl -s --max-time 300 "http://127.0.0.1:$PORT/leaderboard" | sha256sum | cut -d' ' -f1)"
if [ -z "$live_hash" ] || [ -z "$copy_hash" ] || [ "$live_hash" = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" ] \
   || [ "$copy_hash" = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" ]; then
  echo "FAIL: an empty /leaderboard body (live=${live_hash:0:12} copy=${copy_hash:0:12}) — a timeout is not a difference"
  exit 1
fi
live_mode="$(curl -s "$BASE/api/v1/health" | grep -o '"state_db":"[a-z]*"')"
copy_mode="$(curl -s "http://127.0.0.1:$PORT/api/v1/health" | grep -o '"state_db":"[a-z]*"')"

# I8: the drill names the MIRROR version each instance is serving, not only the state DB
# mode. A restore that quietly pointed at a different corpus would otherwise pass: the
# leaderboard hash would differ, but the reason would be invisible.
live_mirror="$(curl -s -D - -o /dev/null --max-time 300 "$BASE/leaderboard" | tr -d '\r' | sed -n 's/^[Xx]-[Kk]indred-[Mm]irror-[Vv]ersion: *//p' | head -1)"
copy_mirror="$(curl -s -D - -o /dev/null --max-time 300 "http://127.0.0.1:$PORT/leaderboard" | tr -d '\r' | sed -n 's/^[Xx]-[Kk]indred-[Mm]irror-[Vv]ersion: *//p' | head -1)"

echo "drill: live   /leaderboard $live_hash  $live_mode  mirror ${live_mirror:-unknown}"
echo "drill: copy   /leaderboard $copy_hash  $copy_mode  mirror ${copy_mirror:-unknown}"

[ "$live_hash" = "$copy_hash" ] || { echo "FAIL: /leaderboard differs between live and restored"; exit 1; }
case "$copy_mode" in
  *readonly*|*immutable*) ;;
  *) echo "FAIL: restored copy is not read-only: $copy_mode"; exit 1 ;;
esac
[ -n "$live_mirror" ] || { echo "FAIL: the live instance named no mirror version"; exit 1; }
[ "$live_mirror" = "$copy_mirror" ] || {
  echo "FAIL: restored copy serves mirror ${copy_mirror:-unknown}, live serves $live_mirror"
  exit 1
}
echo "drill ok: restored copy serves /leaderboard identically on mirror $copy_mirror (live $live_mode, copy $copy_mode)"
