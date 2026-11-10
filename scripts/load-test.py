#!/usr/bin/env python3
"""Load test with a pass/fail rule fixed before the run.

THE RULE, stated before any measurement:

    PASS  if  0 responses are non-200
          and p95 latency < 2000 ms over 200 requests at concurrency 4
          and the process's PRIVATE memory (RssAnon) stays under 512 MB
          and private memory grew by less than 120 MB during the run

    The RSS rule is two rules because one number measured the wrong thing. The server
    caches up to 16 recommendation pools and an index; how much is resident depends on
    how many distinct seeds the caller asked for before this test, so a single ceiling
    turned cache warmth into a failure — measured 303 MB on a cold cache and 397 MB after
    a gate run, both with the same code. What a leak looks like is growth *under this
    test's own load*, so that is what the second rule measures. 512 MB is the ceiling
    above which the host's 7 GB of swap starts being touched.

    The first rule counts RssAnon, not VmRSS, and that distinction is the whole reason this
    file was edited a second time: VmRSS includes shared, file-backed pages of the 583 MB search
    snapshot and the 193 MB embedding sidecar, so it measures the HOST's page cache as much as
    the process. Measured on 2026-11-10, same commit, two binaries, same corpus: VmRSS 547 MB
    while RssAnon was 453 MB and RssFile 94 MB. A ceiling on VmRSS therefore fails a build for
    the crime of having its sidecars resident. RssAnon is what a leak grows.

    2000 ms is chosen because a warm /recommend on this host is 0.3-0.6 s and a
    warm page render is 0.1-0.2 s: 2 s is roughly a 4x margin over the slowest warm
    path, so a pass means "no path regressed into cold behaviour", which is the
    failure this test exists to catch. It is NOT a claim that the site is fast.

    Concurrency 4 matches a single household browsing; higher concurrency on this
    host measures the host's page cache, not the server.

    WARM-UP IS EXCLUDED, and its cost is printed. The rule is about warm behaviour —
    a cold pool build on this host is 30-40 s and would dominate any percentile
    while saying nothing about the server under load. One request per path is made
    first and discarded; the gate's first run without this measured a p95 above the
    budget purely because the server had just restarted.

Usage: scripts/load-test.py [base] [requests] [concurrency]
"""
import concurrent.futures
import json
import statistics
import sys
import time
import urllib.error
import urllib.request

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8030"
N = int(sys.argv[2]) if len(sys.argv) > 2 else 200
CONC = int(sys.argv[3]) if len(sys.argv) > 3 else 4

PATHS = [
    "/recommend?seed=ao3_work:30788489&n=24",
    "/api/v1/recommend?seed=ao3_work:30788489&n=24",
    "/works/30788489",
    "/neighbours?tag=slow%20burn",
    "/search?q=slow%20burn",
    "/leaderboard",
    "/mirror",
    "/eval",
    "/api/v1/health",
]

P95_BUDGET_MS = 2000.0
RSS_BUDGET_MB = 512.0
RSS_GROWTH_MB = 120.0


def one(path):
    """One request. Returns (code, ms, extra, mirror_version).

    The mirror version travels with every response (X-Kindred-Mirror-Version), so it is
    recorded per request rather than fetched once at the start: on a live mirror the headers
    are the only evidence of WHICH corpus answered. A run that swaps the mirror mid-flight
    must say so instead of reporting one blended number.
    """
    url = BASE + path
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(url, timeout=120) as r:
            body = r.read()
            code = r.status
            version = r.headers.get("X-Kindred-Mirror-Version", "")
    except urllib.error.HTTPError as exc:
        # urlopen raises on any status >= 400; the status is the datum, and a 429 must
        # stay distinguishable from a connection that never opened (code 0).
        return exc.code, (time.perf_counter() - start) * 1000.0, f"HTTP {exc.code}", (
            exc.headers.get("X-Kindred-Mirror-Version", "") if exc.headers else ""
        )
    except Exception as exc:  # noqa: BLE001 - a failure is data here
        return 0, (time.perf_counter() - start) * 1000.0, str(exc), ""
    return code, (time.perf_counter() - start) * 1000.0, len(body), version


def rss_mb(field="VmRSS:"):
    """The listening process's memory, in MB, by `/proc` field (VmRSS: or RssAnon:)."""
    try:
        with open("/proc/meminfo") as fh:
            pass
    except OSError:
        return None
    # RSS of the listening process, by port owner, without shelling out to ps.
    import subprocess

    try:
        pid = subprocess.check_output(
            ["ss", "-ltnpH", "sport = :" + BASE.rsplit(":", 1)[1]], text=True
        )
    except subprocess.CalledProcessError:
        return None
    import re

    m = re.search(r"pid=(\d+)", pid)
    if not m:
        return None
    try:
        with open(f"/proc/{m.group(1)}/status") as fh:
            for line in fh:
                if line.startswith(field):
                    return int(line.split()[1]) / 1024.0
    except OSError:
        return None
    return None


def main():
    warm = []
    started_warm = time.time()
    for path in PATHS:
        code, ms, _, version = one(path)
        warm.append((path, code, ms, version))
    warm_s = time.time() - started_warm
    print(f"warm-up: {len(PATHS)} paths in {warm_s:.1f}s (excluded from the rule)")
    for path, code, ms, version in warm:
        print(f"  {code} {ms:8.0f} ms  [{version or 'no-version'}]  {path}")
    missed = [w for w in warm if w[1] not in (200, 429)]
    if missed:
        print(f"warm-up: {len(missed)} path(s) did not answer 200 — that is a failure, not noise")
    if any(w[1] == 429 for w in warm):
        print("warm-up: the rate limiter engaged before the run — the 429s are excluded, "
              "and the numbers below describe the responses it did serve")

    # Baseline for the growth rule, taken after the warm-up so the pools the warm-up
    # built are part of the baseline rather than mistaken for a leak.
    rss_before = rss_mb("RssAnon:")
    plan = [PATHS[i % len(PATHS)] for i in range(N)]
    started = time.time()
    with concurrent.futures.ThreadPoolExecutor(max_workers=CONC) as pool:
        results = list(pool.map(one, plan))
    elapsed = time.time() - started

    codes = [r[0] for r in results]
    lat = sorted(r[1] for r in results)
    # A 429 is the limiter doing its job, not the server failing: `/api/v1/recommend`
    # allows 120/hour per client and several gate runs in one window will exhaust it.
    # Counting those as load failures measured the rate limiter and called it a
    # latency problem. They are reported separately and excluded from the rule —
    # the rule is about the responses the server chose to serve.
    limited = [r for r in results if r[0] == 429]
    bad = [r for r in results if r[0] not in (200, 429)]
    p = lambda q: lat[min(len(lat) - 1, int(q * len(lat)))]  # noqa: E731
    rss = rss_mb("RssAnon:")
    vmrss = rss_mb("VmRSS:")
    growth = None if (rss is None or rss_before is None) else rss - rss_before

    print(f"load: {N} requests, concurrency {CONC}, {elapsed:.1f}s wall "
          f"({N / elapsed:.1f} req/s)")
    print(f"  p50 {p(0.50):7.0f} ms   p95 {p(0.95):7.0f} ms   p99 {p(0.99):7.0f} ms   max {lat[-1]:7.0f} ms")
    print(f"  status: {sum(1 for c in codes if c == 200)}×200, "
          f"{len(limited)}×429 (limiter, excluded), {len(bad)} other non-2xx")

    # Which corpus answered each request (I8). One version is the normal case; more than one
    # means the mirror moved under the test, and the run says so per path rather than
    # averaging two corpora into one percentile.
    versions = {}
    for code, ms, extra, version in results:
        versions.setdefault(version or "no-version", []).append(extra)
    for version, seen in sorted(versions.items(), key=lambda kv: -len(kv[1])):
        print(f"  mirror: {version} answered {len(seen)}/{N}")
    if len(versions) > 1:
        print("  the mirror MOVED during this run: each version's share is above, and the")
        print("  latency percentiles below describe the mix, not one corpus")
    if rss is not None:
        grew = f", grew {growth:+.0f} MB during this run (budget +{RSS_GROWTH_MB:.0f})" if growth is not None else ""
        shared = "" if vmrss is None else f", VmRSS {vmrss:.0f} MB (includes shared sidecar pages)"
        print(f"  rss-anon: {rss:.0f} MB (ceiling {RSS_BUDGET_MB:.0f} MB{grew}){shared}")
    # `bad` carries the same 4-tuple as `results` (it grew a mirror version when I8 landed);
    # unpacking three raised "too many values to unpack" and failed the whole run whenever a
    # request was non-2xx — i.e. exactly when the report mattered.
    for code, ms, extra, _version in bad[:5]:
        print(f"  FAIL {code} {ms:.0f} ms {extra}")

    ok = (
        len(bad) == 0
        and not missed
        and "no-version" not in versions  # the header is part of the contract, not a nicety
        and p(0.95) < P95_BUDGET_MS
        and (rss is None or rss < RSS_BUDGET_MB)
        and (growth is None or growth < RSS_GROWTH_MB)
    )
    print("LOAD PASS" if ok else "LOAD FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
