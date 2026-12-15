# Chain-merges workspace

An example with real merges: routes that join, from sources at the same rate
and at different rates, an event from outside the image, and two unrelated
chains sharing one core. Every case runs in one image, and each bringup's
`launch/system.contract.yaml` states it, so an end-to-end chain analysis has
real merges to judge.

```
src/pair_src_pkg/    two 10 Hz sources, /pair/a and /pair/b, on one clock
src/pair_pkg/        approximate pair AT the bound: 52 ms = T/2 + 2 ticks
src/pair_tight_pkg/  the same pair BELOW the bound: 20 ms window
src/sample_src_pkg/  a 50 Hz and a 5 Hz source
src/sample_pkg/      a 20 Hz timer sampling both, `sampled: true`
src/event_pkg/       an external event with `min_rate` (/event/in) and
                     without it (/event/in_unbounded)
src/chain{1,2}_head_pkg/, src/chain{1,2}_tail_pkg/
                     two unrelated chains, 20 Hz and 25 Hz, each on its own
                     task, both on core 0
src/merges_bringup/  the image, `[image.linux]`; the chains share the core
                     with no reservation, so they are coupled
src/reserved_bringup/ the same nodes, `[image.linux_reserved]`; each chain's
                     task has a budget per period (a reservation)
```

What the contract states and where:

- **Merges** are node paths. The pair is `trigger: { input: [a, b] }` with
  `sync: { policy: approximate, max_interval: … }`. Two inputs of period T
  with no stated jitter always find a match within T/2, plus one kernel tick
  of release lateness each: with the 1 ms tick `system.toml` states
  (`[timing.profiles]`), 52 ms is at that bound and 20 ms is below it. A sampled input is `sampled: true` on a subscription read by a timer
  path, with no `sync:`.
- **The external event's rate** is stated where the image receives it, on
  `event`'s subscription: `min_rate` and `arrival_curve.min_interarrival`.
  The unbounded copy states only the ceiling, so its chain names the missing
  `min_rate` instead of a bound.
- **Reservations** are `system.toml` facts on the task the chain binds to
  (`[tasks.<name>] budget` and `period`), never contract keys.
- **Chains** are `event_chains:` entries naming their two topics; the route
  between them is derived.

nano-ros has no message synchroniser, so `pair` and `pair_tight` match stamps
in their own state. Each sample carries its publisher's clock in
milliseconds, and every merged output publishes the older stamp, its data
age.

Every node states one callback group, so each runs on the task its group is
bound to; a node's groups never span two tasks.

Build and run (`packages/testing/nros-tests/tests/chain_merges_e2e.rs` does
both, on both bringups):

```bash
nros build linux              # merges_bringup
nros build linux_reserved     # reserved_bringup
```
