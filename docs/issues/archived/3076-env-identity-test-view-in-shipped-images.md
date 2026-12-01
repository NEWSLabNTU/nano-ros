---
id: 3076
title: "Issue 3064's env-identity test view was compiled into every shipped image, so `view()` made an indirect call on the node-init path that a static stack walk cannot bound"
status: resolved
type: bug
severity: medium
area: [core, safety]
related: [issue-3064, issue-2739]
found: 2026-12-02
resolved: 2026-12-02
---

Found after re-cut 8 by NXP 175, reported by 243.

## What happens

The safety island's static stack walk grew by 1,288 B between re-cut 7 and
re-cut 8. The growth traces to issue 3064's fix.
`nros_node::executor::env_identity::view()` asked `TestView::for_this_thread()`
first, in every build. That function loads an `AtomicPtr` and transmutes it to
`fn() -> usize`, the test's thread key, then calls it. So every shipped image
carried an untyped indirect call on the node-init path. It never fires outside
a test, because nothing in an image sets a test view, but a static walk cannot
know that and so cannot bound it.

## Why

`TestView`, `set_for_tests` and `clear_for_tests` were `#[doc(hidden)]` but
not gated. nros-c's route tests call `set_for_tests` from another crate, and a
dependency is never built `cfg(test)`, so a plain `cfg(test)` gate would have
left nros-c's tests unable to reach the hook. That is presumably why it was
left ungated.

## Resolution

The test branch of `view()`, plus `TestView`, `StaticStr`, `TEST_VIEW`,
`ThreadKey`, `set_for_tests` and `clear_for_tests`, are now behind
`cfg(any(test, feature = "test-hooks"))`. `test-hooks` is a new nros-node
feature that is off in every image. nros-node's own tests reach the hook
through `cfg(test)`. nros-c turns `nros-node/test-hooks` on as a
dev-dependency feature, so only its test build has it. In production,
`view()` now reads only the two slots and `STATED_NODE_COUNT`.

Acceptance:

- Production `view()` is only the slot reads.
- The island's walk drops by the 1,288 B, or nros-node's own frame shows the
  delta (NXP 175 re-walks it at this PR's head).
- Both route-view suites and issue 3064's mutation still pass.
- A plain `cargo build -p nros-node` does not enable `test-hooks`
  (`cargo tree -e features`).

Sweep: every other test hook in a shipped crate is already behind `cfg(test)`
or a test feature. The one exception is `nros_log::rosout::reset_for_test`.
It is ungated, but no production path reaches it: only its own crate's tests
call it. The remaining function-pointer transmutes (callback_trace's sink,
smoltcp's `wait_idle`, mps2's `wake`) are deliberate production seams, not
test hooks.
