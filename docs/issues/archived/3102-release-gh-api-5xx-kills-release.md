---
id: 3102
title: "One GitHub HTTP 502 ends a release build: the release path's `gh` calls never retry a server error"
status: resolved
type: bug
severity: medium
area: [release, ci]
related: [issue-2325]
found: 2026-12-04
---

## What

A `release-nros.yml` rehearsal (run 47203927154, 2026-12-03) failed its
x86_64 row in `Stage the prefix`, with nothing wrong in the release:

```
File "scripts/release/record-lane-runs.py", line 87, in lane_record
File "scripts/release/record-lane-runs.py", line 68, in gh_json
RuntimeError: gh run view 47040640037 --repo NEWSLabNTU/nano-ros --json jobs: HTTP 502: Server Error (https://api.github.com/repos/NEWSLabNTU/nano-ros/actions/runs/47040640037/jobs?per_page=100)
```

`record-lane-runs.py` reads the API about 60 times per release (each lane's
runs, their jobs, each board-results artifact), and one 5xx on any of them
ended the job. A publish run would have died the same way. Under RFC-0148 D4
this is a flaky red: not reproducible, so it gets an issue and a fix on main.

## Class

Every Python `gh` caller on the release path had its own copy of the same
helper, none retrying: `record-lane-runs.py` (`gh_json`, `gh_board_results`),
`scripts/lib/board_history.py` (the same two, which `lane-health.py` reads),
and `release-lanes-green.py` (`gh_json`). `nightly-select.py`'s `gh()` and the
`prune-nightlies.py` that phase-595 W3 adds are the same shape; they move to
the helper once their open PRs land, so this change does not collide with them.

A second defect sat in `gh_board_results`: ANY failure of `gh run download`,
a 5xx included, returned None, which means "this run uploaded no
board-results". A server error silently dropped a run's results from every
board history.

## Fix

`scripts/lib/gh_retry.py`, one helper:

- retries only when gh exits non-zero AND stderr names an HTTP 5xx
  (`HTTP 5NN` or a 5xx status text); a 4xx, including a refused rate limit,
  and a non-HTTP failure are returned at once;
- at most 4 calls, waiting 10, 30 and 60 s between them (~100 s worst case,
  against a release job's 120 min);
- prints every retry to stderr, so a log shows that the server was flaky;
- returns the last failure as it came, never hidden.

The three callers import it. `gh_board_results` raises on a 5xx that outlasts
the retries, instead of reading it as "no artifact". The self-test (9 cases:
502 then success, 404, 403 rate limit, non-HTTP failure, persistent 5xx and
its backoff, a status-text 503, a 4xx, a run id with 5xx digits) runs in
`just check release-lanes-green`; removing the 5xx condition and setting one
attempt each fail it.

## Release branches

`release/nros12` runs the same `record-lane-runs.py`; if its build needs the
fix, it reaches the branch as `git cherry-pick -x` of this commit.
