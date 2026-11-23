#!/usr/bin/env python3
"""Export the Kindred arena's JSONL vote log to a plain offline dataset.

Review C5: pairwise judging belongs in an offline tool that writes a dataset, not in
the serving path. This is the offline half. It reads arena-votes.jsonl as written by
the current web route and emits only well-formed comparisons. It does not touch the
web app or the state database.
"""
import argparse
import json
import sys
from pathlib import Path


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("votes", type=Path, help="path to arena-votes.jsonl")
    ap.add_argument("-o", "--out", type=Path, required=True, help="dataset JSONL to write")
    args = ap.parse_args()

    kept = rejected = 0
    seen = set()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.votes.open(encoding="utf-8") as src, args.out.open("w", encoding="utf-8") as dst:
        for lineno, line in enumerate(src, 1):
            line = line.strip()
            if not line:
                continue
            try:
                row = json.loads(line)
                a = int(row["a"]); b = int(row["b"])
                verdict = row["verdict"]
                at = int(row["at"])
                src_name = row.get("src", "web")
                assert verdict in ("a", "b", "draw"), "bad verdict"
                assert a != b, "self-vote"
                assert src_name in ("web", "gate"), "bad source"
                assert a > 0 and b > 0 and at > 0, "bad id or timestamp"
                key = (a, b, verdict, at)
                assert key not in seen, "duplicate"
            except (ValueError, TypeError, KeyError, AssertionError) as exc:
                rejected += 1
                print(f"skip line {lineno}: {exc}", file=sys.stderr)
                continue
            seen.add(key)
            dst.write(json.dumps({"at": at, "a": a, "b": b, "verdict": verdict, "src": src_name}) + "\n")
            kept += 1
    print(f"arena dataset: {kept} kept, {rejected} rejected -> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
