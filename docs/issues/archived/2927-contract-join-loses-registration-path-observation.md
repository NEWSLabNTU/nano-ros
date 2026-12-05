---
id: 2927
title: "Once a contract names a subscription by its resolved name, the probe's registration observation no longer joins, so the row is priced as buffered"
status: resolved
resolved: 2026-12-05
resolved_in: "the contract join resolves a written relative name against its node's namespace"
type: bug
area: [sizing, cli, orchestration, memory]
severity: low
related: [2926, 2425, 1594]
found: 2026-11-24
---

## What happens

The tutorial's sensor workspace launches `sensor_node` in the `/sensor`
namespace, and its subscription is written `reading`. The workspace's
sizing descriptor states that subscription's `registration_path` from the
metadata probe until a `system.contract.yaml` is added. After that, it
refuses the field.

Measured on `main` at `cdb14ab4ab`, tutorial replay (installed track, qemu,
`mps2-an385-freertos`, release), sizing descriptor before and after the
chapter's contract:

| track | before (`basis = "probe"`) | after (`basis = "contract"`) |
| --- | --- | --- |
| Rust | topic `/reading`, `registration_path = "in_place"` | topic `/sensor/reading`, `registration_path` refused |
| C | topic `/reading`, `registration_path = "typed_bound"` | topic `/sensor/reading`, `registration_path` refused |

The refusal reads: "no per-endpoint observation was joined onto this row …
none that is CURRENT could be attributed to this endpoint by the contract join
(no workspace named to this producer, a stale or missing sidecar, a remapped
node, a relative written name, or a key that is not unique on both sides)".

A refused row keeps its receive region, which is RFC-0100's safe direction.
The cost on the Rust image is `EXECUTOR_BACKING` +3,072 B (`nros-mem-report.py
--baseline`). That more than cancels the contract's own savings there
(transient-local slots −1,344, service buffers −324, `data` −1,776). So the
tutorial's Rust "after" image is 560 bytes larger than its "before".

## What is known

Both descriptors come from the same workspace, the same build and the same
probe sidecars. Only the contract was added. So the observation exists; what
changes is the key the row is looked up by. Without a contract the row
carries the WRITTEN name (`/reading`, the namespace not applied), and with
one it carries the RESOLVED name the contract states (`/sensor/reading`).
The contract's QoS attributes onto the row (it gains `depth = 1`), so the
join of the contract itself succeeds. It is the sidecar's observation that no
longer attributes.

Not yet established: whether the sidecar join keys on the written name while
the contract join resolves the namespace, or the reverse. The refusal lists
five causes and does not say which one fired, which is itself worth fixing.

## What would close it

The same endpoint states the same `registration_path` with and without a
contract when its node is namespaced and its name relative (the tutorial's
shape). The refusal, where one remains, names the cause that fired.
Acceptance: the tutorial's Rust "after" image has `EXECUTOR_BACKING` equal to
the "before" image's, less what the contract's depths save.

## Found with

Issue 2926, the same replay. The tutorial chapter's RAM claim broke in all
three tracks.

## Progress (2026-12-05)

**The key.** The probe's sidecar records the subscription's written name with
its kind (`{"value": "reading", "kind": "relative"}`), and the CLI kept only the
value. `contract_join` keyed on that and refused any name that is not
absolute, so the probe row never matched the contract's `/sensor/reading` and
its observation never reached the model row. Without a contract no join runs,
which is why the observation survived there.

**The fix (draft).**
- **The join resolves the written name** against the namespace and name of
  the one node that runs the component (from the model's node FQN), with
  `nros_core::names::expand_name`. That is the runtime's own expansion,
  moved from `nros-node::names` into `nros-core` so the build tooling reaches
  the same spelling; `nros-node` re-exports it. It resolves only where the
  answer is certain:
  - a remapped node is still refused;
  - a component run by several nodes, or by none, is refused as ambiguous.
- **A row left unobserved now carries the cause that fired**
  (`EntityDecl::observation_refusal`), and the descriptor prints it instead of
  the five-cause list.

Unit tests:
- `a_namespaced_relative_subscription_joins_and_lends_its_observation` (the
  tutorial's shape);
- `a_relative_name_needs_exactly_one_node_for_its_component`;
- `a_relative_topic_resolves_against_its_nodes_namespace`.

## Resolution (2026-12-05)

**The scratch workspace.** No in-tree workspace has the tutorial's shape, so
one was built for this check:
- `nros new sensor_ws --board mps2-an385-freertos --lang rust --template listener`;
- its subscription rewritten to the relative `chatter`;
- a launch file putting the node in `/sensor`;
- the scaffold's contract moved beside the launch file, naming
  `/sensor/chatter`;
- a `linux` host image declared for the census.

It was built three ways. `EXECUTOR_BACKING` comes from the image's symbol
table, and `registration_path` from the subscription's descriptor row:

| build | `registration_path` | `EXECUTOR_BACKING` |
| --- | --- | --- |
| no contract | `in_place` | 31,552 |
| contract, CLI at the main tip | refused (the five-cause text) | 42,856 |
| contract, this fix | `in_place` | 31,552 |

- **The issue reproduces** on the main tip, and with the fix the contract
  image equals the contract-less one.
- **The size of the refusal:** +11,304 bytes on this image. The tutorial's
  image measured +3,072, but it differs in this image's receive region.
- **No depth saving here.** This contract states only `durability`, so the
  equality is exact.

**Not re-measured: the tutorial chapter** (`book/src/tutorial/tell-the-build.md`).
That book re-measure is a separate docs item, together with issue 2926's.

