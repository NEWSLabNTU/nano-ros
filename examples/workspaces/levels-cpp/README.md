# ws-levels-cpp - three preemption levels on Zephyr

The fixture for the preemption-level runner. Three C++ components, one wall timer
each, and nothing else: no `[tasks.*]`, no `group_tasks`. The contract beside
the launch file states each timer's rate, and the derivation gives one
preemption level per distinct rank.

| Node | Timer | Callback | Level |
| --- | --- | --- | --- |
| `urgent` | 20 ms (50 Hz) | prints `[urgent] tick=N` | 0 (most urgent) |
| `middle` | 50 ms (20 Hz) | `[middle] begin=N`, runs 15 ms, `[middle] end=N` | 1 |
| `lazy` | 200 ms (5 Hz) | `[lazy] begin=N`, runs 60 ms, `[lazy] end=N` | 2 |

On Zephyr the long callbacks run with `k_busy_wait`, which keeps the thread
ready, so the only way another marker prints between a `begin=` and its
`end=` is a more urgent level's worker preempting it. The test
(`realtime_sched_tasks_e2e`, cell `zephyr/cpp-levels`) checks the order: an
`[urgent]` tick inside a `[middle]` pair, `[urgent]` and `[middle]` markers
inside a `[lazy]` pair, and never a less urgent marker inside a more urgent
pair. It also checks each spawned level's stack is the derived one.

The `freertos_posix` image runs the same three nodes on the FreeRTOS POSIX
simulator, where each level is a FreeRTOS task and the long callbacks spin on
the platform clock. `realtime_sched_tasks_e2e` (cell `freertos-posix/cpp-levels`)
checks the same order there, that the urgent level missed no activation, and
reports the period it kept and how often each level was preempted. Its router
listens on the image's baked locator, port 11291.

The `mps3_an536` image runs them on the Cortex-R52 FreeRTOS board under QEMU,
dialling the host router through the user-network gateway (`10.0.2.2:8091`).
The same cell reads it as row `freertos/cpp-levels-an536`: the board has no
matrix axis of its own, so it shares the mps2 C++ realtime cell and its port.

## The real-time verification images

Three more Linux images share this bringup, each with its own launch file.
The three-node `linux` and `zephyr` images above launch none of their nodes,
and those nodes are the only reason the bringup has `[tasks.*]` and
`group_tasks` at all.

| Image | Launch | What it runs |
| --- | --- | --- |
| `linux_s1` | `s1.launch.xml` | the flight-controller scenario: `attitude` (1 kHz, 300 us of work, 1 ms deadline) and `load` (5 ms of CPU at 10 Hz) on two derived levels |
| `linux_s1_flat` | `s1_flat.launch.xml` | the same two nodes bound to one authored sched task: the negative control |
| `linux_budget` | `budget.launch.xml` | `load_capped` (10 ms of CPU per release) on the `capped` sched task, 2 ms per 10 ms under `SCHED_DEADLINE`, beside the boot level `load_boot` |

`attitude` prints one `[attitude] window=` line per 1000 releases, with how
many release gaps exceeded period plus deadline. `load` prints one
`[<name>] tick=` line per release, with the CPU it burned, the wall time that
took, and its longest stretch off the CPU. `packages/testing/nros-tests/tests/rt_sched_levels_e2e.rs`
reads both. It runs only on a lane that claims `rt-sched`, because without
`CAP_SYS_NICE` the kernel refuses every level's priority and budget. The test
runs each image in a docker container granted it, so no `sudo`; the book's
[Real-Time Execution Model](../../../book/src/background/execution-model.md)
chapter says how to run it.

They share one bringup, so their node packages and launch files live in one
place. Each image still builds in a cmake tree of its own
(`build/posix-zenoh-linux-demo_bringup-<image>/cmake`), with a runtime sized
for exactly that image.

## Configure

```sh
source ./activate.sh
cd examples/workspaces/levels-cpp
nros configure
```

`just zephyr build-fixtures` syncs and builds the Zephyr image
(`examples/fixtures.toml`, row `workspace-zephyr-cpp-levels`).

## What a level costs

`python3 scripts/nros-mem-report.py --levels <zephyr.exe>` prints the per-level
cost and `--check` compares it with what the entry generated. The three levels
are worker threads over ONE executor per core; native_sim, `.bss`:

| | earlier: an executor per level | now: workers over one executor |
| --- | --- | --- |
| executor contexts | 3 x 3,144 | 3,184 |
| executor backings | 3 x 11,288 | 18,408 (every level's members) |
| scheduler | 88 | 336 (3 seats of 104) |
| thread objects | 2 x 176 | 2 x 176 |
| total | 43,736 | 22,280 |

A spawned level is its seat (104 B: its worker record and its wake object's
waiter), its thread object (176 B) and its derived stack (16,384 B here, in
`.noinit`), plus its members' share of the one backing; each spawned level
also takes one platform wake object from the heap at open.
