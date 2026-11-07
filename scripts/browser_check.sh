#!/usr/bin/env bash
# Real-browser hydration check. The SSR HTML already contains the blurbs, so
# counting them proves nothing about the client. This looks for markup the
# server NEVER emits — the results list's aria-live region and the tune panel —
# and fails on an uncaught exception in the browser log.
#
# Uses a local Playwright-managed Chromium if present; set CHROME to override.
set -uo pipefail
BASE="${1:-http://127.0.0.1:8031}"
SEED="${2:-ao3_work:30788489}"

CHROME="${CHROME:-}"
if [ -z "$CHROME" ]; then
  for c in "$HOME"/.cache/ms-playwright/chromium-*/chrome-linux64/chrome \
           "$HOME"/.cache/ms-playwright/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell; do
    [ -x "$c" ] && CHROME="$c" && break
  done
fi
if [ -z "$CHROME" ]; then
  echo "browser-check: SKIPPED (no chromium found; set CHROME=…)"
  exit 2
fi

url="$BASE/recommend?seed=$SEED"
log=$(mktemp)
dump() {
  "$CHROME" --headless=new --no-sandbox --disable-gpu --disable-dev-shm-usage \
    --virtual-time-budget=25000 --timeout=60000 --dump-dom "$url" 2>"$log"
}
dom=$(dump)
rc=$?
# The first recommend after a restart can outlast one budget (cold page cache),
# which is a slow server, not a broken client. Retry once before judging.
if [ $rc -ne 0 ] || [ -z "$dom" ] || ! printf '%s' "$dom" | grep -q 'aria-live'; then
  dom=$(dump); rc=$?
fi

fail=0
if [ $rc -ne 0 ] || [ -z "$dom" ]; then
  echo "browser-check: FAIL chrome exited $rc with no DOM"
  sed -n '1,10p' "$log"
  exit 1
fi

blurbs=$(printf '%s' "$dom" | grep -o 'class="work blurb' | wc -l)
live=$(printf '%s' "$dom" | grep -o 'aria-live' | wc -l)
tune=$(printf '%s' "$dom" | grep -o 'tune-panel' | wc -l)
ssr=$(printf '%s' "$dom" | grep -o 'id="ssr"' | wc -l)

echo "browser-check: blurbs=$blurbs aria-live=$live tune-panel=$tune ssr-marker=$ssr"

[ "$blurbs" -ge 1 ] || { echo "  FAIL no li.work.blurb in the rendered DOM"; fail=1; }
# Client-only: the server emits neither.
[ "$live" -ge 1 ] || { echo "  FAIL no aria-live after hydration (client did not run)"; fail=1; }
[ "$tune" -ge 1 ] || { echo "  FAIL no tune panel after hydration"; fail=1; }
# A successful hydration replaces the SSR fallback.
[ "$ssr" -eq 0 ] || { echo "  FAIL the SSR fallback is still in the DOM"; fail=1; }

if grep -qiE "uncaught|TypeError|ReferenceError|Failed to load module" "$log"; then
  echo "  FAIL browser reported an error:"
  grep -iE "uncaught|TypeError|ReferenceError|Failed to load module" "$log" | head -3
  fail=1
fi

rm -f "$log"
if [ "$fail" -ne 0 ]; then echo "browser-check: FAILED"; exit 1; fi
echo "browser-check: OK"
