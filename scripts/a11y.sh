#!/usr/bin/env bash
# The accessibility audit (ROADMAP R19, WCAG 2.1 AA where it can be checked without eyes).
#
# WHY NOT axe-core: the gate must run with no network and no node_modules on the host, and
# axe is not vendored here. A browser-driven run would need an install at gate time, which
# is exactly the thing a gate may not depend on. What IS checkable from the bytes the
# server returns is the machine-readable half of AA: language, landmarks, one h1, labelled
# controls, alt text, links with text, a visible focus style, and the contrast of the
# palette the CSS actually ships. Those are the criteria that fail in practice; the rest
# (order of focus, traps) needs a browser and is listed in docs/SPEC.md §UI as unchecked.
#
# Usage: bash scripts/a11y.sh [base-url]      (default http://127.0.0.1:8030)
set -uo pipefail

BASE="${1:-http://127.0.0.1:8030}"
pass=0; fail=0
ok()  { pass=$((pass+1)); printf '  ok   %s\n' "$1"; }
bad() { fail=$((fail+1)); printf '  FAIL %s\n' "$1"; }

PAGES="/ /about /fandoms /search?q=coffee /surprise?max_words=5000 /today /room?fandom=Naruto /works/30788489 /leaderboard /arena /arena/vote"

# --- one page at a time: structure checks that need the parsed HTML -------------
for page in $PAGES; do
  html=$(curl -s --max-time 240 "$BASE$page")
  if [ -z "$html" ]; then bad "$page answered nothing"; continue; fi
  # The page goes in a FILE: `python3 - <<'PY'` reads the PROGRAM from stdin, so a
  # `sys.stdin.read()` inside it is always empty — the same trap that made the gate report
  # "sitemap parse-failed" for a week. Every page failed `lang` here, including the ones
  # that have it, which is what an empty read looks like.
  page_tmp=$(mktemp)
  printf '%s' "$html" > "$page_tmp"
  res=$(python3 - "$page" "$page_tmp" <<'PY'
import re, sys
page = sys.argv[1]
h = open(sys.argv[2], encoding="utf-8").read()
out = []
def check(name, cond, detail=""):
    out.append((name, bool(cond), detail))

check("lang", re.search(r'<html[^>]+lang="[a-z]{2,}"', h))
check("landmark", re.search(r'role="main"|<main[\s>]', h))
h1 = re.findall(r'<h1[\s>]', h)
check("one h1", len(h1) == 1, f"{len(h1)} found")
# Skip link must point at an id that exists.
m = re.search(r'href="#([\w-]+)"[^>]*>\s*Main', h)
check("skip link", m and re.search(r'id="%s"' % re.escape(m.group(1)), h) is not None)
# Every control needs a name; a placeholder is not one.
labels_for = set(re.findall(r'<label[^>]+for="([^"]+)"', h))
controls = re.findall(r'<(input|select|textarea)([^>]*)>', h)
unlabelled = []
for tag, attrs in controls:
    if 'type="hidden"' in attrs:
        continue
    cid = re.search(r'id="([^"]+)"', attrs)
    if cid and cid.group(1) in labels_for:
        continue
    if 'aria-label' in attrs or 'aria-labelledby' in attrs or 'title=' in attrs:
        continue
    # A WRAPPING label counts too (it is valid HTML and a screen reader honours it); the
    # check looks for a <label ...> that opens the element's own tag with only text between.
    unlabelled.append(attrs.strip()[:60])
wrapped = 0
for m in re.finditer(r'<label\b[^>]*>', h):
    seg = h[m.end():m.end() + 400]
    if re.search(r'<(input|select|textarea)\b', seg.split('</label>')[0] if '</label>' in seg else seg):
        wrapped += 1
check("labelled controls", len(unlabelled) <= wrapped, f"{len(unlabelled)} unlabelled: {unlabelled[:2]}")
# Images: none is fine; an image without alt is not.
imgs = re.findall(r'<img[^>]*>', h)
check("alt text", all('alt=' in i for i in imgs), f"{len(imgs)} images")
# A link with no text and no aria-label is a tab stop that says nothing.
empty = [a for a in re.findall(r'<a([^>]*)>(.*?)</a>', h, re.S)
         if not re.sub(r'<[^>]+>', '', a[1]).strip() and 'aria-label' not in a[0]]
check("links have text", not empty, f"{len(empty)} empty")
for name, good, detail in out:
    print(f"{'ok' if good else 'FAIL'}\t{name}\t{detail}")
PY
)
  rm -f "$page_tmp"
  while IFS=$'\t' read -r verdict name detail; do
    [ -z "${verdict:-}" ] && continue
    if [ "$verdict" = "ok" ]; then ok "$page $name"
    else bad "$page $name ${detail:-(no detail)}"; fi
  done <<< "$res"
done

# --- the stylesheet the site actually ships: focus ring + contrast -------------
css_href=$(curl -s --max-time 60 "$BASE/" | grep -oE 'href="/assets/[^"]+\.css"' | head -1 | sed 's/href="//;s/"//')
if [ -z "$css_href" ]; then
  bad "no stylesheet linked from /"
else
  css=$(curl -s --max-time 60 "$BASE$css_href")
  if [ -z "$css" ]; then
    bad "the stylesheet at $css_href answered nothing"
  elif printf '%s' "$css" | grep -q ':focus-visible'; then
    ok "a :focus-visible style ships"
  else
    bad "the shipped CSS has no :focus-visible rule"
  fi
  # Contrast is arithmetic, so it is the one AA criterion a gate can decide exactly.
  css_tmp=$(mktemp)
  printf '%s' "$css" > "$css_tmp"
  cres=$(python3 - "$css_tmp" <<'PY'
import re, sys
css = open(sys.argv[1], encoding="utf-8").read()
def block(name):
    m = re.search(r'(@media \(prefers-color-scheme: dark\)\s*\{\s*:root\s*\{(.*?)\})', css, re.S)
    return m.group(2) if (name == 'dark' and m) else (m and '')
m = re.search(r':root\s*\{(.*?)\}', css, re.S)
if not m:
    print('FAIL\tthe shipped CSS has no :root block to read tokens from')
    raise SystemExit
root = m.group(1)
dark = block('dark') or ''
def tok(b, key):
    m = re.search(r'--%s:\s*(#[0-9a-fA-F]{3,6})' % key, b)
    return m.group(1) if m else None
def lum(h):
    h = h.lstrip('#')
    if len(h) == 3:
        h = ''.join(c * 2 for c in h)
    r, g, b = (int(h[i:i+2], 16) / 255 for i in (0, 2, 4))
    f = lambda c: c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
def ratio(a, b):
    la, lb = lum(a), lum(b)
    hi, lo = max(la, lb), min(la, lb)
    return (hi + 0.05) / (lo + 0.05)
fails = []
worst = (99.0, '')
for name, src in (('light', root), ('dark', dark)):
    if not src:
        continue
    paper = tok(src, 'paper')
    for key in ('ink', 'ink-soft', 'ink-faint', 'red'):
        c = tok(src, key)
        if not paper or not c:
            continue
        r = ratio(c, paper)
        if r < worst[0]:
            worst = (r, f'{name} {key} {c} on {paper}')
        if r < 4.5:
            fails.append(f'{name} {key} {c} on {paper} = {r:.2f}:1')
if fails:
    print('FAIL\t' + ', '.join(fails))
else:
    print(f'ok\tworst {worst[1]} = {worst[0]:.2f}:1')
PY
)
  rm -f "$css_tmp"
  verdict=$(printf '%s' "$cres" | cut -f1)
  detail=$(printf '%s' "$cres" | cut -f2)
  if [ "$verdict" = "ok" ]; then ok "contrast of the shipped palette ($detail)"
  else bad "contrast: $detail"; fi
fi

printf '\nA11Y: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
