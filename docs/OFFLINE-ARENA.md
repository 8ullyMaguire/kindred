# Kindred — the arena becomes an offline dataset (2026-11-23)

Review C5 said a pairwise judging arena belongs in an offline tool that writes a dataset, not in the serving path:
the web route adds a write path, state and JavaScript to a recommendation service. The 2026-11-07 port notes say the
Go arena that wrote the archived votes was retired, while `POST /arena/vote` still appends to `arena-votes.jsonl`.

## What is delivered now

`tools/export_arena_dataset.py` converts the existing `arena-votes.jsonl` into a clean dataset:

```
python3 tools/export_arena_dataset.py <arena-votes.jsonl> -o <dataset.jsonl>
```

It rejects self-votes, bad verdicts, bad ids/timestamps, duplicates and unknown sources, and prints a count. No Rust
build, no web route and no production data were touched. A four-line fixture acceptance printed:
`arena dataset: 1 kept, 3 rejected`, with the three named skip reasons.

## Sequenced removal (gated, not done)

The offline half is not the whole row. The serving path still has `POST /arena/vote` at `pages_extra.rs:53` and the
submit handler at `pages_extra.rs:2903`. **Decision:** remove the write route and its JS form, keep the read-only
leaderboard/rank pages as historical views of the archived dataset, and point future judging at the exported JSONL.

The removal is a Rust change and needs a compile and targeted test on the build host; it is gated B17. Exact unblock:
a delegate on the build host removes the POST route and form, then runs the router test that asserts the route is gone
and a test that the export tool still reads existing votes. No claim is made that this has happened.

## Not claimed

No production route removed, no vote data changed, no Rust build or test run, no deploy.
