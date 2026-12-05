---
id: 3126
title: "test_c_xrce_talker_starts gives the talker 5 s to its first publish, and a green run takes 4.5 s of that"
status: open
type: bug
severity: medium
area: [rmw-xrce, testing, ci]
related: [phase-590, 1932]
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
