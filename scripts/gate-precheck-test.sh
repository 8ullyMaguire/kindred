#!/usr/bin/env bash
# The precheck's own arms — the thing that has to be able to fail.
#
# Driven by KINDRED_GATE_LOAD_MAX rather than by faking /proc/loadavg: a check whose only input is a
# real file can only be tested on the machine, at whatever the machine happens to be doing.
set -uo pipefail
here="$(dirname "$0")"
pass=0
fail=0
ok()  { pass=$((pass+1)); printf '  ok   %s\n' "$1"; }
bad() { fail=$((fail+1)); printf '  FAIL %s\n' "$1"; }

# 1. over the threshold: must refuse, and must say why
out="$(KINDRED_GATE_LOAD_MAX=0.0001 bash "$here/gate-precheck.sh" 2>&1)"; rc=$?
if [ "$rc" -eq 2 ] && printf '%s' "$out" | grep -q "NO VERDICT (host busy"; then
  ok "a busy host is refused with exit 2 and the number ($out)"
else
  bad "busy host was not refused: rc=$rc out=$out"
fi

# 2. under the threshold: must proceed
out="$(KINDRED_GATE_LOAD_MAX=100000 bash "$here/gate-precheck.sh" 2>&1)"; rc=$?
if [ "$rc" -eq 0 ] && printf '%s' "$out" | grep -q "^load "; then
  ok "a quiet host proceeds ($out)"
else
  bad "quiet host was refused: rc=$rc out=$out"
fi

# 3. forced: must proceed even under a threshold it fails, and must say so
out="$(KINDRED_GATE_FORCE=1 KINDRED_GATE_LOAD_MAX=0.0001 bash "$here/gate-precheck.sh" 2>&1)"; rc=$?
if [ "$rc" -eq 0 ] && printf '%s' "$out" | grep -q "forced"; then
  ok "KINDRED_GATE_FORCE=1 overrides and admits it ($out)"
else
  bad "force did not override: rc=$rc out=$out"
fi

# 4. the default threshold is 4 × cores, not a number someone liked
cores="$(nproc)"
out="$(env -u KINDRED_GATE_LOAD_MAX bash "$here/gate-precheck.sh" 2>&1)"
if printf '%s' "$out" | grep -q "threshold $((cores * 4))"; then
  ok "the default threshold is 4 x cores ($((cores * 4)))"
else
  bad "default threshold is not 4 x cores: $out"
fi

printf 'PRECHECK: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
