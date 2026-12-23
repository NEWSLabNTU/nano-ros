# The rta_check differential

`src/rta_check.rs` ports rlm's proved response-time check
(`RlmProofs.Check.answer` and `answerAll`) to Rust. This directory holds the
evidence that the port answers as the Lean checker does:

- `cases.jsonl`: 600 cores in rlm's `rta-check` case format (version 1),
  written by `scripts/dev/gen-rta-check-cases.py` (fixed seed). Each claim
  holds the analysis's own fixed points for its task, left as found or
  perturbed (a bound one too small, an early start, a dropped job, less
  blocking, a shorter busy period, one unit less of the pass count than
  the check asks, a burst's bound at its period, or larger numbers than
  needed), and some cores state a premise as broken or leave it unstated.
- `lean-answers.jsonl`: what rlm's `lake exe rta-check` prints for those
  cases, at rlm commit `a8eb06b`.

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
