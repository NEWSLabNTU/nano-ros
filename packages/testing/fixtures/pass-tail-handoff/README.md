# Pass-tail handoff (test fixture)

The measurement behind `freertos_pass_tail_handoff_e2e`, on FreeRTOS on
MPS2-AN385 under QEMU.

```
src/urgent_pkg/   — the urgent level: a 10 ms timer that logs its worst wait.
src/piece_a_pkg/  — the less urgent level: a 100 ms timer and a 20 ms tick.
src/piece_b_pkg/  — the same, so the level's pass tail has two pieces.
src/demo_bringup/ — two images: `handoff` (the lock released between pieces)
                    and `handoff_whole` (held across the whole tail).
```

On `handoff` the urgent level waits for one tick; on `handoff_whole`, the
negative control, it waits for both. Not a copy-out example.
