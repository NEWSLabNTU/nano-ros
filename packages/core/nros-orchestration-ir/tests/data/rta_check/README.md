# The rta_check differential

`src/rta_check.rs` ports rlm's proved response-time check
(`RlmProofs.Check.answer` and `answerAll`, and `answerTail` and
`answerAllTail`, which charge a pass's tail to the jobs before it), with the
lock facts it judges under a ceiling protocol or priority inheritance, to Rust.
This directory holds the evidence that the port answers as the Lean checker
does:

- `cases.jsonl`: 1400 cores in rlm's `rta-check` case format, written by
  `scripts/dev/gen-rta-check-cases.py` (fixed seed). Each claim
  holds the analysis's own fixed points for its task, left as found or
  perturbed (a bound one too small, an early start, a dropped job, less
  blocking, a shorter busy period, one unit less of the pass count than
  the check asks, a burst's bound at its period, or larger numbers than
  needed), and some cores state a premise as broken or leave it unstated.
  The first 600 are version 1. The next 200 are version 2 and state a tail
  with each level's cost (`facts.tail_cost`): most claims hold the fixed
  points over the charged costs, some over the plain ones (so the charge
  breaks the bound), and some cores have a task holding a level above its
  own on a charged level (refused), leave a level's cost unlisted (cost 0),
  or state no tail at all (the costs are not read). The next 200
  are version 3 and state one or two shared locks (`facts.lock_facts`,
  `facts.nested`): most are under a ceiling protocol or priority
  inheritance with every section stated and none nested, so the claims hold
  the fixed points with each section (or, under inheritance, the sum of
  every task behind) in the blocking; some break one premise of the judged
  locks (a plain lock, a section not stated, a ceiling below a taker, nested
  or unstated nesting), and some state `locks` false or not at all beside
  the facts. The next 200 are version 4 and state each task's own tail
  (`facts.tail_cost` by `task`), where `R` ends (`r_ends`, the end of the
  tail or of the callback) and the lock the tails run under
  (`facts.tail_lock`): most claims hold the fixed points over each task's
  cost plus its own tail, with the tail lock a ceiling at the most urgent
  level and each tailed task's longest hold as its section; some hold them
  over the plain costs (so the charge breaks the bound), and some leave a
  hold or handoff unstated or state a section shorter than the hold.
  The last 200 are version 5: version 4 cases from a seed of their own,
  each task stating its releases `proved`, `unproved` or nothing, so the
  claims reach `unanalysable releases` (an unproved task on the claim's
  level or a more urgent one) beside every format 4 answer.
- `rlm-cases.jsonl` and `rlm-expected.jsonl`: ros-contract's own goldens,
  `proofs/tests/rta-check-cases.jsonl` and `rta-check-expected.jsonl`, copied
  at the same commit. The test
  `rta_check::tests::the_port_answers_every_ros_contract_golden_as_lean_does`
  asks the port for every answer line, and a refusal to decode where Lean
  refuses (the error text is not compared).
- `lean-answers.jsonl`: what rlm's `lake exe rta-check` prints for those
  cases, at rlm commit `8a7f6dd` (tag v0.3.71).

The test `rta_check::tests::the_port_answers_every_generated_case_as_the_lean_checker_does`
compares the port's answer to every one of them, and fails if the cases stop
reaching each kind of answer.

To remake both files, with rlm checked out at the commit above and its Lean
toolchain installed:

```sh
scripts/dev/gen-rta-check-cases.py > packages/core/nros-orchestration-ir/tests/data/rta_check/cases.jsonl
(cd <rlm>/proofs && lake build rta-check && lake exe rta-check) \
    < packages/core/nros-orchestration-ir/tests/data/rta_check/cases.jsonl \
    > packages/core/nros-orchestration-ir/tests/data/rta_check/lean-answers.jsonl
```

When the port follows a newer rlm commit, remake the answers there and
update the commit named here and in `src/rta_check.rs`.
