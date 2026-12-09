---
id: 2968
title: "nano-ros frames over the 4 KiB stack-frame cap, held in the max-frame baseline until they shrink"
status: migrated
type: tech-debt
severity: low
area: [stack-floor, nros-node, boards]
related: [issue-2815, issue-2070, issue-3072, phase-557]
found: 2026-11-25
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5774
---

**Remaining (2026-12-05):** each frame shrunk below 4,096 B or given a reasoned `[[frame_allow]]`; b489f2b76b added baseline rows, which the acceptance does not count.

## What

`just check max-frame` caps any single stack frame in nano-ros's own code at
`max_frame` (4,096 B, `config/stack-floors.toml`), because one `sub sp` larger
than an MPU guard jumps it with no fault (issue 2815). Frames that already
exist are held in the shrink-only baseline `config/max-frame-baseline.json`.

The release tier-2 run (run-matrix 45533259451) found frames the baseline did
not hold. Half of them were baseline rows under another symbol spelling, and
some came from other lanes' leftover builds; the check now keys and scopes
correctly. The rest are real frames that existed before the baseline was
written but were never in a build it read. They are baselined, not shrunk,
so the gate passes today. This issue lists them so they shrink.

Each row is in the baseline; `seen_in` names a build that has it. Measured on
host 175 with `just build-test-fixtures lane=tier2-nightly` at main 939ac840b2,
then `python3 scripts/check-max-frame.py --write-baseline --merge`.

| frame | size | where | why it is big | fix |
| --- | ---: | --- | --- | --- |
| ~~`Executor::register_lifecycle_services_named`~~ | ~~8,120 B~~ → 348 B | Zephyr C lifecycle images (mps2) | FIXED. Not the state machine: on the C backend a service handle is 648 B, the five were live in the frame at once, and passing them to `try_new_boxed` as an array copied them again (3,240 B); the `~/transition_event` publisher added ~600 B. The announcement queue is four small records and was not a factor. | The servers' allocation comes first; each service is created and written into it by an out-of-line helper (`put_lc_srv`, ≤ 1,660 B, called in turn, never nested), and the publisher and runtime state are built out of line too. `LifecycleRuntimeState::try_new_boxed` replaces a `Box::new` that aborted on an exhausted heap; that is now `TransportError::BadAlloc`. Measured on `build-cortex-m-ws-c-lifecycle-pair-xrce`; baseline row deleted. |
| ~~`ExecutorSink::create_node`~~ | ~~17,856 B~~ → 1,696 B | bare-metal `baremetal-listener-serial` (mps2) | ALREADY FIXED, by issue 2992: the launch-seed loop that parsed each value into a local `ParameterValue` (~8 KiB) left this frame in phase-566 W4, and since then the store parses the text straight into its slot. The row stayed because the baseline is shrink-only and nothing lowers a row on its own. | Measured with `just build qemu` at main: `push {r4-r7, lr}` + `subw sp, #1676`; the row is deleted. The other nine bare-metal rows measure exactly their baseline size. |
| `node_runtime::install_in_with_launch_params<T>` | 7.4-9.1 KB per node type | every Rust image | MEASURED on the NuttX action client: the node's `register` inlines into it. Each typed declaration built a 1,840 B `EntityMetadata` and passed it to `__declare_entity` by value, so the frame held two copies of it beside about 2.9 KB of its string temporaries. The 1,660 B sink and 1,100 B frame/context sat alongside. | FIXED for that image (7,480 → 3,496 B; row deleted). Every typed declaration now goes through one `#[inline(never)] #[track_caller]` helper, `declare_in_place`: 3,048 B on that image. It builds the metadata once, and the value travels on by `&mut` through `__declare_entity` and `FrameSink::create_entity`. The other fourteen rows are the same generic on other images. Each is deleted once its own build measures it under the cap. |
| ~~`Executor::register_action_client_raw`~~ | ~~6,888 B~~ → 552 B | C action client (FreeRTOS mps2) | FIXED, with the typed path (`create_entity` closure #6 on the Rust baremetal RTIC action client, 6,816 → 976 B). Not the core's buffers (issue 2360 had them in place already): the four endpoint handles (648 B each on the C backend) were created together and handed to the core by value, beside seven 256 B names. | The entry's region comes first; each endpoint is created and written into it in place by its own out-of-line writer (`put_ac_send_goal`, `put_ac_cancel_goal`, `put_ac_get_result`, `put_ac_feedback`, ≤ 1,960 B each, called in turn; one writer with a `match` measured 3,904 B, its arms' locals side by side). A failed endpoint drops the ones written before it and gives the region back (`abandon_pending_entry`), tested at each of the four positions on both paths. Measured on `action_bringup` (`freertos_action_client`, C; `baremetal_action_client_rtic`, Rust); three baseline rows deleted. `_sized`'s 9,424 B row on the Zephyr talker was expected to shrink the same way and measured 560 B there on 2026-12-07; its row is deleted (below). |
| ~~`Executor::pass`~~ | ~~4,512 B~~ → 2,848 B | NuttX isr-wake image (`isr-wake-nuttx-qemu-arm`) | FIXED. The `use_sim_time` reconciliation in the pass's prelude creates the `/clock` subscription, and `create_clock_sub` inlined into the pass, so a registration that runs at most once per executor put three by-value 644 B backend handles into the frame of every pass. On the FreeRTOS talker, which inlines less of it, the pass was 3,112 B. | `create_clock_sub` is `#[cold] #[inline(never)]`, a 3,312 B frame of its own. Measured on the isr-wake image; baseline row deleted. |
| FreeRTOS `app_task_entry_runtime` / `_bare` / `_sched_tasks`, mps2 `run_bare` | up to 10,056 B | board entries | MEASURED 2026-12-07 on the FreeRTOS workspace talker at main cc9b29282f: `app_task_entry_runtime` 5,800 → 3,856 B, under the cap with no change here. The 1,944 B drop matches issue 3008's out-of-line `Executor::open` (2b76172695, 1.2 to 2.1 KB). The rows are stale and are lowered or deleted from one nightly's per-image report, which also takes `run_bare` and the raised rows below. generic over the user's app closure, which is inlined, AND the board's own boot bring-up / executor open / `init_hardware` inline beside it, so the frame is part ours, part the user's | call the user closure out of line (`#[inline(never)]` on a small trampoline): then the board's own frame is measurable on its own, and only the closure, which is the user's, needs a `[[frame_allow]]` |
| `create_entity` closure (`out_of_line<...create_entity...>`) | 5,744 B | Zephyr Rust talker | grew 24 B since the baseline | with the registration-path work above |
| raised rows | +8 to +120 B | board entries, `create_entity` | since the baseline was written (2026-11-22): every FreeRTOS `app_task_entry_runtime` grew 24 B (5,776 to 5,800 B), `app_task_entry_bare` 120 B, `_sched_tasks` 40 B, mps2 `run_bare` 8 B; param_five_node's `app_task_entry_runtime` is 7,072 B because its app is larger | the board-entry fix above |

### Added 2026-12-01: newly judged leaves, not growth

The tier-2 nightly of 2026-12-01 failed `max-frame` on five frames. Four are new
keys and one is a raised row. All come from leaves that joined the tree after the
baseline was written (commit 0b770ede24, 2026-11-25):

- `lifecycle-freertos-mps2` (commit e22905498c, 2026-11-28);
- the Zephyr board-example talker and listener (commits 7f8477165f and
  16040781f3, 2026-11-29/30).

The two nightlies between them (a797054dbb, c9cf98690d) never ran `max-frame`.
Each size equals, or falls inside, the range of the existing rows for the same
generic. They are in the baseline, measured at main 7991091627 with the
tier2-nightly coordinates built for the freertos and zephyr modules.

| frame | size | seen in | same generic already baselined at |
| --- | ---: | --- | --- |
| `app_task_entry_runtime<Mps2An385, freertos_rust_entry closure>` | 6,280 B | lifecycle-freertos-mps2 | 5,800–7,072 B (ten other FreeRTOS entries) |
| `install_in_with_launch_params<lc_rust_talker::Talker>` | 7,784 B | lifecycle-freertos-mps2 | `freertos_rs_talker::Talker` 7,784 B |
| `install_in_with_launch_params<talker_node::Talker>` | 8,048 B | Zephyr mps2 board-example talker | `talker_pkg::Talker` 8,048 B |
| `install_in_with_launch_params<listener_node::Listener>` | 7,752 B | Zephyr mps2 board-example listener | `listener_pkg::Listener` 9,128 B |
| `out_of_line<…create_entity s3…>` | 4,544 → 4,552 B | lifecycle-freertos-mps2 | 4,544 B, seen in a Zephyr talker the baseline did read |

Each new key is a user type wrapped by a nano-ros generic. Issue 3072 stops that
reading as a new frame. The fixes above shrink these rows with the rest of their
families.

### Fixed 2026-12-07: a parameter declaration builds its value in place

A `ParameterValue` is about 8 KiB. Declaring a parameter built the default,
any `--ros-args -p` override and the stored value as separate locals and moved
them into the store, so the `create_entity` Parameter arm and the declare path
under it each carried two or three of them.

The declaration now fills the store slot in place.
`ParameterServer::declare_with(node, name, fill)` hands the slot to a writer.
`Executor::declare_parameter_on_with` is the entry the node runtime's Parameter
arm calls. `declare_parameter_overridden` / `declare_parameter_resolved` write
the override, or else the default, into that slot. An override whose text is
not the declared type still logs and keeps the default (RFC-0015 §9.6).

Before is the baseline row. After is `llvm-readobj --stack-sizes` over the
image's `stack-floor/llc` objects, built from this change.

| frame | image | before | after |
| --- | --- | ---: | ---: |
| `create_entity` closure s7 (the Parameter arm) | Zephyr Rust talker (`build-cortex-m-rust-talker-serial-zenoh`) | 16,880 B | 496 B |
| `Executor::declare_parameter_overridden` | NuttX action client (`workspace-rust-nuttx-action-client`) | 8,720 B | 384 B |

Two more rows fell below the cap in the same two builds and are deleted. This
change is not what shrank them:

| frame | image | before | after | why |
| --- | --- | ---: | ---: | --- |
| `register_action_client_raw_sized` | Zephyr Rust talker | 9,424 B | 560 B | The action-client fix above, as that row expected. |
| `create_entity` closure s6 (the action-client arm, which calls `put_ac_*`) | NuttX action client | 7,048 B | 1,232 B | The same fix. |

Two rows on the Zephyr talker also measured under the cap and are KEPT:

| frame | baseline | measured on the talker |
| --- | ---: | ---: |
| `Executor::ensure_parameter_store` | 8,824 B | 816 B |
| `parameter_services::read_parameter_value_into` | 8,648 B | 80 B |

Neither function's source changed after its row was written, so the drop is not
explained. Each is also the only row its function has. `check-max-frame` bounds
a function on an image with no row of its own by the function's largest row on
any image. So deleting the talker's row would fail every other image that
instantiates the function over 4,096 B, and one does: the NuttX isr-wake image
(`isr-wake-nuttx-qemu-arm`) measured `read_parameter_value_into` at 8,400 B on
2026-12-07. Both rows wait for the nightly-report change, which reads every
image.

Four baseline rows are deleted in this commit.

### Fixed 2026-12-07: the parameter decoder's empty string array

`parameter_services::read_parameter_value_into` decodes one wire
`ParameterValue` into the store's staged slot in place. It measured 8,400 B
on the NuttX isr-wake image (`isr-wake-nuttx-qemu-arm`) and 80 B on the
Zephyr talker. Its only baseline row was the talker's 8,648 B.

The IR showed one 8,327 B local. The string-array arm took its empty value
from a `const`, and that build materialised the constant as a zeroed local
before copying it into the slot. The other array arms wrote
`heapless::Vec::new()` and compiled to a tag and a length.

The string-array arm now writes `heapless::Vec::new()` too: 8,400 → 88 B on the
isr-wake image. The function is not generic, so the fix holds on every image,
and its row is deleted. It is the same row the parameter-declaration fix above
kept, for exactly this image. The doc comment said the constant was the cheaper
spelling, and it now records the measurement that says otherwise.

## Acceptance

Each frame shrinks below 4,096 B, or is shown to be inherent and gets a
reasoned `[[frame_allow]]`. Its baseline row is lowered or deleted in the same
commit, measured on the build its `seen_in` names.
