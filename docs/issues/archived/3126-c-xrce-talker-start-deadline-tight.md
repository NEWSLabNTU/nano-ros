---
id: 3126
title: "test_c_xrce_talker_starts gives the talker 5 s to its first publish, and a green run takes 4.5 s of that"
status: resolved
resolved: 2026-12-05
type: bug
severity: medium
area: [rmw-xrce, testing, ci]
related: [phase-590, 1932, 3071, 3128]
found: 2026-12-05
---
## Seen
`c_xrce_api::test_c_xrce_talker_starts` was one of two real failures in the
tier 2 nightly (pairwise cover) job of run-matrix 47318829483, attempt 2, on
`nano-ros-runner-newslab-server-241`, at the `release/nros12` head after the starter-image budget pick (#5476).
The junit rewrite counted `Real failures: 2 / 2`; the other 205 nextest
failures were `[SKIPPED:lane]`.

The test failed after 5.8 s:

```
C XRCE talker did not initialize: ProcessFailed("c-xrce-talker did not print
`Publishing: '` 1 time(s) within 5s (saw 0). Output:
[INFO] nros: [6832258.843021] boot config: domain 0 (default), locator 127.0.0.1:40158 (env), rmw xrce (baked)
[INFO] nros: [6832259.655073] qos: publisher '/rosout' created without LIFESPAN: ...
[INFO] nros: [6832259.655165] arena larger than needed: 56/74240 bytes claimed at first spin. ...
```

The Agent the test started was still running, with no output. So the
session opened, the publisher was created and the executor reached its first
spin, about 0.8 s after boot. The first `Publishing:` line did not appear in
the 4 s after that.

## Why this is a flake and not a release red
- In the green pairwise run at the previous branch head, before that pick
  (run 47015632961, attempt 5), the same test passed in **4.549 s**, against
  the same 5 s deadline.
- The pick between the two heads changes only the starter-image budget and docs.
  Neither touches the XRCE client, the C talker or the harness.
- Tier 2 at the same head did not select this coordinate (lane skip), so it
  gives no evidence either way.

A run that passes with 0.45 s left is a deadline the lane's own load can
cross. This is the shape issue 1932 recorded for this file's listener twin
(session open under full-sweep load, solo 20/20). That issue measured the
session open at ~105–134 ms even under 32 busy loops, so the time goes
elsewhere: between the first spin and the first timer publish.

## What closes this
The test waits for a readiness edge with a budget the start-up can actually
need, not a wall-clock guess:
1. Measure where the 4.5 s goes in a green run: boot to session open,
   session open to first spin, first spin to first publish. The talker's own
   timestamps give the first two. The third is the timer period, plus the
   reliable-stream flush of the first sample.
2. Size the deadline from those numbers, with the slack written down beside
   them. Do not add a retry: there are none in nextest by rule, and this is a
   start race to fix.
3. If step 1 shows the first publish waits on the Agent (a reliable write
   held until an acknowledgement), that is a finding about the client, not
   the test. File it separately.

Until then, this test failing alone in a loaded pairwise run, with the
session open and the first spin reached, should be read as this issue.

## Resolution

Measured on an aarch64 host (2026-12-05), spawn to first publish:

| Condition | Time |
| --- | --- |
| Solo | 1.12 s: the 1 s timer plus about 0.12 s for session open, entities and first spin |
| Talker and Agent on one CPU shared with 8 busy loops | 1.18 s |
| Agent alone starved of CPU | 1.29 s |
| Agent paused for 3 s right after its session opened | no publish delayed |

The last row means `rcl_publish` does not wait on the Agent here, so step 3's
finding about the client did not appear. The nightly's 4 s stall after the
first spin did not reproduce, and no cause is claimed for it.

The deadline is no longer a number. Every start-up wait in `c_xrce_api.rs`
ends on the client's own readiness edge through `wait_for_xrce_client_ready`
(issue 3071):

- a dead Agent or an exited client fails at once and names its stage;
- only a client that reports nothing is cut off, by the helper's 45 s
  watchdog, so a slow host slows the test down instead of failing it.

Three other changes in the same file:

- the two server waits were discarded (`let _ … 15 s`), so a server that never
  came up surfaced as a client timeout. They now fail as themselves;
- the communication test waits for both sides before it counts samples;
- the talker test asserts a LOWER bound: the first publish is the first timer
  callback, so it never comes sooner than one 1 s period after spawn.

With the change, `c_xrce_api` passed 5/5 solo, and 5/5 three times pinned to
2 CPUs with 8 busy loops (first publish 1.19 s each time).
