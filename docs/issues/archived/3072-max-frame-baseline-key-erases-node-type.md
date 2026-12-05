---
id: 3072
title: "The max-frame baseline keys a generic per user type, so every new node or app reads as a new frame"
status: resolved
type: tech-debt
severity: low
area: [stack-floor, build]
related: [issue-2968, issue-2815]
found: 2026-12-01
---

## What happens

`scripts/check-max-frame.py` keys `config/max-frame-baseline.json` on the
monomorphised symbol, with only rebuild noise removed (`stable_name`). A
generic that nano-ros owns but a USER instantiates therefore gets one key per
user type:

- `node_runtime::install_in_with_launch_params<T>`, one row per node type
  (`<lc_rust_talker::Talker>`, `<talker_node::Talker>`,
  `<listener_node::Listener>`, ...);
- the FreeRTOS `app_task_entry_runtime<F>`, one row per app closure.

Each instance is the same nano-ros code around a different user type, and
their sizes sit in one band (7.4–9.1 KB for the node runtime). But a fixture
leaf that adds a new node type, or a build the baseline never read, has no row
under that key, so the gate fails it as a new frame although nothing grew.
The tier-2 nightly of 2026-12-01 failed this way on four frames from leaves
added after the baseline was written. None had grown; each is the same size
as, or smaller than, an existing row for the same generic. They were added
through a reviewed `--write-baseline --merge` and are listed in issue 2968.

The same shape will recur on the next new node, in every downstream project,
where the baseline is ours and the node types are theirs.

## Fix plan (after the release cut)

Key a generic that nano-ros owns by the function with its type arguments
erased when those arguments are a user's type, and keep the largest size any
instance has:

- In `stable_name`, replace the generic arguments of a function whose
  defining crate is ours with a placeholder when an argument's crate is not
  ours (v0 `I...E` args; the crate test is the one `is_ours` already makes).
- `read_baseline` already folds two rows that share a key to the larger
  size, so existing rows collapse on read; `--write-baseline` rewrites them.
- Keep a per-instance message: the failure names the instance and its build,
  so a real growth in one node's instance is still attributable.

A new node type whose instance stays at or under the family's largest size
then passes; one that grows past it still fails.

Regression test (in `--self-test`): two symbols differing only in a foreign
type argument key alike; two differing in an argument of OUR crate do not.

## Resolution

`stable_name` now reads the v0 grammar far enough to find each instantiation
of a generic defined in one of our crates. When such an instantiation has a
type argument from a crate that is neither ours nor the standard library's,
that argument becomes the placeholder type `p`, each const argument becomes
`Kp` (the node's entity counts come with the node type), and a foreign
instantiating crate after the path is dropped. A type argument of our own
crates, a standard-library type around ours (`Result<(), NodeDeclError>`) and
every lifetime stay, so those instances still key apart. Back-references are
followed on the raw symbol; a stored key's `B_` points at the item being read
and counts as ours, so a stored key reads as itself.

`offenders` keeps a family's largest member per image and records which
instance it was; `compare` names that instance in a failure. The B34 clash
check compares names with the erasure applied, so two members of one family
are not a clash, while two functions that only noise removal merged still are.

Existing rows collapse on read; no two rows of the current baseline are in
one family on one image, so the file is unchanged and the next
`--write-baseline` writes the family keys.

Regression cases in `--self-test`, on symbols rustc emitted: two instances
for two user types (with different consts) key alike; two for two types of
our crate do not; a `core::result::Result` around ours stays; a user crate
that only instantiated our generic leaves the key; family keys are
idempotent; one image's two members are one row at the larger size naming
it; a family's growth fails naming the instance. Mutations of the erasure,
the standard-library rule, the clash check, the instance record, the const
erasure and the instantiating-crate drop each turn a case red.
