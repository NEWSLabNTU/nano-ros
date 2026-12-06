---
id: 2533
title: "Vendored source resolution: should an interop override announce itself, and should the unread `links` keys go?"
status: resolved
resolved: 2026-12-07
resolved_in: "an override of a tree pinned for interop prints the tree, the rung and the pin it displaced on the cargo and cmake roads and in `nros locate --why`; the `links` keys stay"
type: design-question
severity: low
area: [build]
related: [rfc-0101, issue-0500, issue-0507, issue-0594, issue-0616]
found: 2026-11-14
---

**Moved here from RFC-0101 §8, open questions 1 and 3**, when the RFC became
Stable (phase-555 W3, rule A1(a)). Question 2 (how far D3's gate reaches) was
answered by issue 1560's resolution.

1. **Should an override that lands on a pinned-for-interop tree announce
   itself?** `CYCLONEDDS_SOURCE_DIR` silently replaces a pin that is an interop
   decision (issue 0507). Issue 0500's lesson (read the printed line, never
   infer) argues for printing the origin. Nothing in the tree does it today.
2. **Should the eight unread `links` keys be removed?** RFC-0101 D2 says not to
   declare a key nothing publishes on. Six of the eight are generated message
   crates, whose key codegen emits, so removing them is a codegen change rather
   than eight edits.

## Resolution (2026-12-07)

**(1) Resolved: an interop override announces itself.** The rule is issue
0500's: when a source tree pinned for INTEROP is replaced by an override, the
build prints a line naming the tree, the rung that answered (arg, env,
project or local-edit) with its path, and the pin it displaced. A rung that
resolves to the pinned tree itself (the store copy, or the checkout copy at
the pin) prints nothing, and neither does an override whose canonical path is
one of those trees.

- **Data, not a name list.** A `[source.*]` row states `interop = "<why>"`
  when its pin is an interop decision. Only `[source.cyclonedds-src]` carries
  it: an image must speak the Cyclone DDS `rmw_cyclonedds_cpp` ships (issue
  0507). Not marked, each for a stated reason in the index comment:
  zenoh-pico (pinned for the fork's patches; its wire protocol is stable
  across 1.x, so any 1.x tree interoperates with ROS's zenoh router, issue
  0291), the XRCE client (it talks to our agent, not a ROS peer), PX4 and
  NuttX (they are the targets), rosidl (a .msg to IDL converter). Both index
  readers take the key: `nros_build_paths::locate::row_from_index` and the
  CLI's `SourcePackage` (`deny_unknown_fields`), and `sdk_store::locate_row`
  carries it into the ladder's `Row`.
- **One decision.** `nros_build_paths::locate::interop_override(row, ctx,
  answer)` returns the line or `None`; `pinned_trees` names the trees that are
  the pin, and `pin_label` renders the pin (`0.10.5-nros1 (05b3c9ed)`).
- **Cargo road.** `locate::try_source` prints
  `cargo:warning=nano-ros: <line>`; for an interop row it replaces the
  local-edit warning rather than adding a second one.
- **CMake road.** `nros locate --all --format cmake` states each interop row's
  facts (`NROS_LOCATE_INTEROP_<ROW>`, `_NAME_`, `_PIN_`, `_PINNED_`,
  `_ENV_<VAR>`) and, when the ladder's own answer is an override, the judged
  line (`NROS_LOCATE_INTEROP_NOTE_<ROW>`). `NanoRosLocate.cmake`'s
  `_nros_locate_interop_announce` prints it once per configure from
  `nros_locate_source` and `nros_locate_var`; a `-D<VAR>` the ladder never
  saw is judged there against the pinned trees (by `REALPATH`). The line:
  `nano-ros: cyclonedds-src source <path> via <rung> (overrides the interop
  pin 0.10.5-nros1 (05b3c9ed): <why>)`. `ProvideCycloneDDS.cmake` names the
  same path when it self-provisions, and when an installed Cyclone wins
  through `find_package` after such a line it says the announced tree is not
  built, so the two lines never disagree.
- **`nros locate <name> --why`** prints the line as an `interop` step after
  the rungs.
- **Tests.** The Rust decision:
  `locate::tests::an_override_of_an_interop_pin_is_announced_and_the_pin_itself_is_not`.
  The cmake half: `check-locate-configure-inputs`'s interop self-test (a real
  configure against a stand-in CLI: a `-D` over the pin announces once, a `-D`
  naming the pinned tree by another spelling, a row with no `interop`, and the
  ladder's pinned answer stay silent, and the ladder's own judged note is
  printed).

**(2) Declined: the `links` keys stay.** A `links` key is not only `DEP_*`
metadata. Cargo also uses it to refuse two crates linking the same native
library, and with shared target dirs and the duplicate-symbol history (issues
0500, 0594, 0616) that guard is worth keeping even when nothing reads its
metadata.
