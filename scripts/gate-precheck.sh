#!/usr/bin/env bash
# Is this host in a state where a gate result would mean anything?
#
# ROADMAP H8: on 2026-11-10 three gate runs produced three different failures and none was the code —
# rss-anon 535 MB (cache warmth from a second run), backup/restore drill exit 28, "warm recommend
# 67779ms" — while `uptime` read load 73 on four cores because a darkhold build was running in another
# session. Twice a "failure" was contention, which is exactly how a real regression gets dismissed.
#
# A gate that cannot say "not now" manufactures false reds, so this says it: exit 2 (the same code the
# gate already uses for "not a verdict"), with the number that made it refuse.
#
#   KINDRED_GATE_LOAD_MAX   threshold, default 4 × cores
#   KINDRED_GATE_FORCE=1    measure anyway (a busy host is sometimes the only host you have)
set -uo pipefail

cores="$(nproc 2>/dev/null || echo 4)"
max="${KINDRED_GATE_LOAD_MAX:-$((cores * 4))}"
load1="$(awk '{print $1}' /proc/loadavg)"

if [ "${KINDRED_GATE_FORCE:-0}" = "1" ]; then
  printf 'load %s on %s cores (forced: threshold %s ignored)\n' "$load1" "$cores" "$max"
  exit 0
fi

if awk -v l="$load1" -v m="$max" 'BEGIN { exit !(l > m) }'; then
  # The threshold is printed in both branches on purpose: an arm that only reads the refusal message
  # cannot check the number it refused on, and an arm that only reads the proceed message cannot run
  # on a busy host — which is exactly when it is worth running.
  printf 'NO VERDICT (host busy: load %s > threshold %s on %s cores; KINDRED_GATE_FORCE=1 measures anyway)\n' \
    "$load1" "$max" "$cores"
  exit 2
fi

printf 'load %s on %s cores (threshold %s)\n' "$load1" "$cores" "$max"
exit 0
