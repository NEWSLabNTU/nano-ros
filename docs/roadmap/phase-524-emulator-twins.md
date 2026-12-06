# Phase 524 — Emulator twins for the boards adopters hold

**Status (2026-11-16). IN PROGRESS.** Done: W1 (the Nucleo-F767ZI is the one Renode twin, serial and ethernet), W2 (`[tool.renode]`, `hal_stm32`), W3 for the Nucleo (package, registry row, knobs), W4a (the `renode-nucleo` probe track), W4b's Nucleo half (the serial-first chapter, `book_run`, the `renode` runner) and W4c (`PlatformId::ZephyrNucleoF767zi`, the Renode launcher, the smoke cell; its chain-lifetime cases landed with issue 2375 on 2026-11-15). Issue 2379 is resolved: the Zephyr QEMU boards state `[board.run.qemu]` and the a53 SMP cell ACCEPTs. Issue 2388 is resolved: the C++ talker's second transient-local slot no longer reproduces. Open: issue 2629 (FVP model parameters, PR #4056, in review), issue 2202 (its main and tier stack half is still open) and W4b's ethernet follow-up (a Renode tap needs `CAP_NET_ADMIN`). The Pico W has no twin (the 2026-11-06 ruling below). W0 and W5 stay deferred: hardware runs go with the NXP board batch.

**Record to 2026-11-06.** Wokwi ruling (maintainer, 2026-11-06, RFC-0115 Amendment 1, issue 2283): a twin must be free and open source, so Wokwi is no board's twin; the Pico W has no twin and its row is `runs = "none"` until a bench run, the `wokwi-pico` track, `[tool.wokwi-cli]` and the `wokwi` emulator kind are removed, issue 2230 is closed wontfix, and W4b's Pico W half is superseded, not done (see "Ruling 2026-11-06" below). The rest of this line is the record before that ruling. W1 done: one survivor, the Nucleo-F767ZI (serial and ethernet in Renode 1.17.0); the UNO R4 Minima failed (does not fit the RA4M1) and the Pico W was blocked (no `WOKWI_CLI_TOKEN`, no RP2040 in Renode); the Pico W rerun with a token PASSED over serial, so the Pico W is back as the field solutions board (W2 to W4 follow-ups listed under W1; issue 2206 first). RFC-0115 D4 rewritten to match. W2 and W3 ran for the Nucleo first. W2 done: `[tool.renode]` (Linux x86_64 and arm64; macOS has no portable archive) and `hal_stm32` on the 3.7 line; the board row that names them is W3. W3 done: the `nucleo-f767zi-zephyr` package and registry row (manual, 2026-11-01; weekly after W4's probe track), built through the leaf road and booted in Renode. W2 done for the Pico W: `[tool.wokwi-cli]` (all four host keys) and `hal_rpi_pico` on the 3.7 line; `thumbv6m-none-eabi` landed with issue 2206. W3 done for the Pico W: the `rpi-pico-w-zephyr` package and registry row (manual, 2026-11-01; weekly after W4's track), built through the leaf road and booted in Wokwi on 2026-11-02. W4 split (maintainer, 2026-11-02): W4a done, the `renode-nucleo` and `wokwi-pico` probe tracks generated from the registry and listed by the weekly workflow (both rows stay manual: the gate needs a Runtime cell and two maintainers for weekly); W4b (chapters, `book_run`, `nros run`) waits on phase-528 W1/W3/W4 and phase-529. Wokwi left CI (maintainer, 2026-11-02, after the free plan ran out): `wokwi-pico` is no longer weekly and the workflow holds no Wokwi secret; the Pico W twin is user-run, the Renode Nucleo twin is the CI-checked one. Issue 2194 landed (#3015): the twins' RAM knobs are their descriptors' `[knobs]`. W4c added (maintainer, 2026-11-03): the Nucleo gets its own `PlatformId` and a Renode smoke cell, the route RFC-0115 D4 now records. W4c done (2026-11-04): `PlatformId::ZephyrNucleoF767zi`, the `nros_tests::renode` launcher, the Runtime cell and its fixture row, Renode through `just zephyr setup`, and the registry row naming the platform and the track; the row stays manual with one maintainer (maintainer ruling 2026-11-04). W0 (purchase) and W5 (bench runs) DEFERRED (maintainer ruling 2026-11-04: hardware work waits). The Nucleo cell's first green tier-2 run is handed to phase-466 (maintainer ruling 2026-11-04). W4b split (2026-11-05): the Nucleo half done, measured in the `ros2` box (the `renode` runner, because Zephyr 3.7 declares no `run_renode` for the board; the `nucleo-f767zi.md` chapter, serial first; `book_run` and the issue 2169 row; the `renode-nucleo` track replays the chapter's `nros run`); ethernet left as a follow-up (a Renode tap needs `CAP_NET_ADMIN`). The Pico W half stays open: blocked on issue 2230 (no Wokwi runner) and unverifiable here (Wokwi is out of CI and the free quota is gone); superseded by the 2026-11-06 ruling.** Implements
[RFC-0115](../design/0115-emulator-first-board-policy.md). Depends on
phase-522 (the board support registry as the single primitive, RFC-0114) for
the row shape W3 writes and the generator W4 uses, and on phase-523 (adoption
front doors, RFC-0116) for the serial-first chapter shape and the `nros run`
verb W4's chapters are written against.

---

## Why

The three adoption purposes (industrial, field solutions, education) each hold
a physical board; every board a chapter boots today is QEMU or a host
simulator, and every flash line says no probe runs it (issue 2176). RFC-0115
rules that a board enters the book only with an emulator twin that boots the
same ELF the bench runs. This phase buys the boards, runs the spikes that
prove or disprove each twin, installs the emulators through `nros setup`, adds
the surviving boards as registry rows and descriptors, generates their probe
tracks, and records the first hardware runs.

## Work items

Each item ends in an acceptance and a decision step. The decision step is
where a measured result changes the plan, written down before the result is
known.

### W0 — Purchase

- **Status:** BLOCKED (deferred by the maintainer ruling of 2026-11-04: hardware work waits for the NXP board batch)

**DEFERRED (maintainer ruling 2026-11-04):** hardware work waits.

Nucleo-F767ZI, Arduino UNO R4 Minima (not the WiFi variant: same Zephyr reach,
the ESP32-S3 coprocessor is not driven), Raspberry Pi Pico W, USB cables, one
USB-to-UART adapter per bench for a board whose console is not the data link.
Owner: the maintainer.

- **Acceptance:** boards on the bench.
- **Decision:** none; the spikes do not need the hardware.

### W1 — The three spikes

- **Status:** DONE (2026-11-01, bf71ea6b40; the Pico W rerun 2dadd27dab)

Run in the order RFC-0115's "Evaluation and decision steps" gives, each with a
pass or fail log under `tmp/` and the exact commands in the log header.

1. Renode, `arduino_uno_r4_minima`, Zephyr talker over UART bridged to a host
   pty, `rmw_zenohd` on a serial locator, `ros2 topic echo` delivery. One day.
2. Renode, `nucleo_f767zi`, the same over the ST-LINK UART, then over the
   Renode ethernet switch bridged to the host with a `tcp/` locator. Two days.
3. `wokwi-cli`, `rpi_pico`, our Zephyr ELF with the UART routed to the host.
   Half a day.

- **Acceptance:** three logs, each ending in PASS or FAIL with the decisive
  line quoted.
- **Decision step:** rewrite RFC-0115 D4's table to the survivors before W2
  starts. A fail on UNO R4 removes it from the list; a fail on Nucleo ethernet
  keeps the Nucleo serial-only and moves its ethernet chapter behind W5; a fail
  on Nucleo serial removes it; a fail on Wokwi moves the Pico W to Renode if
  the installed Renode has an RP2040 platform, else removes it. If all three
  fail, this phase closes with the record and RFC-0115 is marked Superseded by
  a hardware-first decision.

**Result (2026-11-01). Done. Survivor: Nucleo-F767ZI.** Run in the `ros2`
distrobox at `9e6bf0d4e2` with Zephyr 3.7.0, SDK 0.16.8 and the C talker
(`examples/zephyr/c/talker`, `CONFIG_NROS_TRANSPORT_SERIAL` image shape of the
`talker-serial` row). Tools, pinned: Renode 1.17.0
(`renode-1.17.0.linux-portable.tar.gz`, sha256
`4ba7c68b59e2447f188ef4b4b112fcccd2802582c460beedceb63b84e5605a5f`) and
`wokwi-cli` 0.29.1 (`wokwi-cli-linuxstatic-x64`, sha256
`3c9d6da007d008a3822ab468318037285440055132c59fd659d7306e40f14258`), both from
their GitHub releases, digests matching the published ones.

| Spike | Result | Decisive line | Log |
|---|---|---|---|
| 1. UNO R4 Minima | FAIL | ``region `FLASH' overflowed by 144744 bytes`` / ``region `RAM' overflowed by 144904 bytes`` (best of four builds; 256 KiB / 32 KiB part) | [renode-uno-r4](data/phase-524-w1-renode-uno-r4.log) |
| 2. Nucleo-F767ZI | PASS, serial and ethernet | `data: 'Hello World: 1'` from `ros2 topic echo`, over `serial/serial@40004800` and over `tcp/192.0.2.1:7447` | [renode-nucleo](data/phase-524-w1-renode-nucleo.log) |
| 3. Pico W | FAIL (blocked) | `Error: Missing WOKWI_CLI_TOKEN environment variable.`; Renode 1.17.0 has no RP2040 platform | [wokwi-pico](data/phase-524-w1-wokwi-pico.log) |
| 3. Pico W, rerun | PASS, serial | `data: 'Hello World: 1'` from `ros2 topic echo`, the Pico W ELF in Wokwi, zenoh over UART0 to `wokwi-cli --interactive`, a host pty and `serial/` on the router | [wokwi-pico-rerun](data/phase-524-w1-wokwi-pico-rerun.log) |

Decision applied: the UNO R4 and the Pico W leave the list, the Nucleo keeps
both chapters, and RFC-0115 D4 names the Nucleo alone. W2 adds
`[tool.renode]` only; W3 writes one row (`renode:nucleo_f767zi`); W4
generates `renode-nucleo` only. The field solutions purpose has no twin board
now, which is a maintainer call (a new candidate, or a token for a W1.3
rerun).

What the survivor needs, found by the spike:

- **Module.** `hal_stm32` (the revision zephyr v3.7.0's own `west.yml` pins, 639 MiB shallow)
  is not in `west.yml`'s allowlist; the spike fetched it by hand. W2/W3 add a
  `[zephyr_module.hal_stm32]` row with `lines = ["3.7"]` and mirror it.
- **Rust targets.** `examples/zephyr/rust-toolchain.toml` (nightly-2026-04-11)
  lists no `thumbv7em-none-eabi(hf)`; the spike added them by `rustup target
  add`. Any Cortex-M4/M7 Zephyr board needs them there.
- **Kconfig (serial).** `CONFIG_NROS_TRANSPORT_SERIAL=y`,
  `CONFIG_NETWORKING=n`, `CONFIG_RING_BUFFER=y`,
  `CONFIG_TEST_RANDOM_GENERATOR=y`, `CONFIG_UART_INTERRUPT_DRIVEN=y`,
  `CONFIG_MAIN_THREAD_PRIORITY=5`; the zenoh link takes USART3 (the ST-LINK
  virtual COM port), so the console moves to USART6 (Arduino D0/D1) by
  overlay, and on the bench that console needs a USB-to-UART adapter.
- **Kconfig (ethernet).** Static IPv4 (`NET_CONFIG_SETTINGS`, address, mask,
  gateway); `eth_stm32_hal` comes from the board's `&mac`, entropy from
  `STM32_RNG`.
- **RAM.** sram0 is 384 KiB and the crate pool defaults do not fit it: the
  serial image needed `ZENOH_MAX_LARGE_SUBSCRIBERS = 0` and a 16 KiB kernel
  heap (89.5 % used), the ethernet image also `ZENOH_MAX_SUBSCRIBERS = 1`,
  `ZENOH_SERVICE_BUFFER_SIZE = 1024`, `ZEPHYR_HEAP_SIZE = 32768` (98.2 %
  used). These belong in the descriptor's `[knobs]`. The 32 KiB heap is below
  the C talker's measured 15,152-byte peak plus the 24,576-byte headroom
  floor (39,728), so W3 measures the boot report before settling it, or moves
  stacks or pools to the 128 KiB DTCM.
- **Twin harness.** Renode writes `~/.config/renode` even with `--config`
  (command history and a binaries cache), so a track sets `HOME` for it. The
  ethernet twin needs a tap: no root is required inside `unshare -rn`, which
  must then hold the router and `ros2` too.

**Rerun of spike 3 (2026-11-01, with a Wokwi token). PASS, serial road.**
The maintainer created a Wokwi token (personal account, free plan), and spike
3 ran again with the same `wokwi-cli` 0.29.1 binary, the C talker for
`rpi_pico/rp2040/w`, Zephyr 3.7.0 and `hal_rpi_pico` as an extra module.
Decisive line: `data: 'Hello World: 1'` from `ros2 topic echo /chatter`, the
first sample 6 s after the simulation started, twice on the same ELF. Log:
[wokwi-pico-rerun](data/phase-524-w1-wokwi-pico-rerun.log). The first run's
log stays as it was.

- **The link.** Wokwi's serial monitor is UART0 (GP0/GP1). `wokwi-cli
  --interactive` puts the CLI's stdin on the UART's RX and the serial monitor
  on its stdout, both byte-transparent (zenoh-pico's COBS frames keep their
  0x00 delimiters). `socat` turns that pair into a host pty, and
  `ros2 run rmw_zenoh_cpp rmw_zenohd` opens the pty as a `serial/` locator.
  This is the Nucleo chapter's shape, with `wokwi-cli` in place of the
  ST-LINK virtual COM port. The console moves to UART1 (GP4/GP5). On the bench
  the zenoh link is the GP0/GP1 header pins, so it needs a USB-to-UART
  adapter: the Pico W's USB port is not that UART.
- **WiFi road: not tried.** Serial passed. A host-local router over the Pico W
  WiFi needs Wokwi's private IoT gateway, which the free (Community) plan does
  not include; the private gateway starts at Hobby.
- **The image needs `CONFIG_TICKLESS_KERNEL=n`.** With the board default
  (tickless), Wokwi shows no byte, and Zephyr's own `hello_world` shows none
  either. Under `wokwi-cli -g`, gdb showed UART0 and its pins set up
  correctly, every stop in the SysTick ISR, and `z_sys_post_kernel = false`:
  the kernel never leaves PRE_KERNEL. Wokwi's SysTick does not carry Zephyr
  3.7's tickless `cortex_m_systick` driver. With `CONFIG_TICKLESS_KERNEL=n`,
  `hello_world` prints and the talker passes. The bench can run that image
  too, so "the same ELF on the bench and the twin" holds once the descriptor
  states it. It is not the board default.
- **Three tree gaps, patched only locally (issue 2206).** There is no
  Cortex-M0+ arm in `nros_detect_rust_target()`. Two core-atomics
  read-modify-write sites (`nros-platform-cffi` `log.rs`, `nros-cpp`
  `subscription.rs`) do not build without CAS. Nothing provides the ARMv6-M
  `__atomic_*_4` libcalls that zenoh-pico's C needs. Patches and shim were
  reverted; none is on main.
- **RAM (264 KiB).** The default pools overflow by 211,736 bytes. The image
  needed `ZENOH_MAX_LARGE_SUBSCRIBERS = 0`, `ZENOH_MAX_SUBSCRIBERS = 1`,
  `ZENOH_SERVICE_BUFFER_SIZE = 1024`, `ZEPHYR_HEAP_SIZE = 32768` and
  `ZENOH_MAX_QUERYABLES = 1` to fit, at 94.3 % RAM. The largest remaining
  block is the 83,880-byte executor backing.
- **Plan limits.** The free plan gives 50 simulation minutes per rolling 30
  days and 5 minutes wall clock per session. Hobby / Hobby+ / Pro give
  200 / 500 / 2,000 minutes, with sessions of 5 / 10 / 50 minutes. A twin run
  is about 1 to 1.5 minutes, so a weekly cadence uses about 6 of the 50:
  viable. Two caveats. The quota is per user, so CI shares it with anyone
  developing on the same account (this spike used about 8 minutes). And the
  token is a repository secret that a fork pull request cannot read, so the
  track runs on schedule and dispatch only.

Decision applied (the decision step, literally): Wokwi passes, so the Pico W
rejoins RFC-0115 D4 as the field solutions board. D4's table gains the Wokwi
row, with its conditions. Follow-ups, each in its work item's shape:

- **Before W3: issue 2206.** The Pico W ELF has to build from main with no
  local patch.
- **W2: `[tool.wokwi-cli]`.** A dist row in `[tool.renode]`'s shape: version
  `0.29.1`, upstream's per-host static binaries (we apply nothing, so no
  repack), a `front` link and a `--version` smoke. The floor is measured off
  the artifact, and the hosts with no asset are stated. Also
  `[zephyr_module.hal_rpi_pico]` moves to `lines = ["3.7"]`, and
  `thumbv6m-none-eabi` joins `examples/zephyr/rust-toolchain.toml`. `socat`
  comes from the probe image. The track needs both.
- **W3: a `wokwi:pi-pico-w` row and a descriptor.**
  `packages/boards/nros-board-rpi-pico-w-zephyr/`, with `west_board =
  "rpi_pico/rp2040/w"` and `rust_target = "thumbv6m-none-eabi"`. It carries
  an overlay that moves the console to UART1 and gives UART0 to zenoh, the
  serial Kconfig fragment plus `CONFIG_TICKLESS_KERNEL=n`, and the five RAM
  knobs in `[knobs]`, measured against the boot report before they settle.
- **W4: the `wokwi-pico` track.** `wokwi-cli -q --interactive` bridged by
  `socat` to the router's `serial/` locator, as in the log. It needs a
  `WOKWI_CLI_TOKEN` repository secret, and runs on schedule and dispatch
  only, weekly. (Superseded 2026-11-02: user-run only, never in CI; see
  "Wokwi out of CI" under W4a.)

### W2 — Renode and Wokwi as `[tool.*]` entries

- **Status:** DONE (2026-11-01, df837f0174; the Wokwi half removed by the 2026-11-06 ruling, 8cf3ef6821)

Add `[tool.renode]` and `[tool.wokwi-cli]` to `nros-sdk-index.toml` as RFC-0099
dist rows: pinned version, per-host URL and sha256, a measured `floor`
(`scripts/sdk/measure-dist-floor.py`), `smoke` rows the release job runs. The
surviving boards' `[board.*]` rows name them in `packages`, so
`nros setup <board>` installs the twin with the toolchain. `nros doctor` reports
them. Nothing is installed by hand or by apt; the probe container is the
measurement of that.

- **Acceptance:** `nros setup <board> --dry-run` prices the emulator;
  `check-dist-floors` green; a pristine container reaches a running emulator
  from the chapter's setup block alone.
- **Decision step:** if a tool has no redistributable archive for a host we
  claim (Wokwi CLI's licence or Renode's portable build), the row carries
  `floor` and dist for the hosts it has and the chapter says which hosts the
  twin runs on; a twin that runs on no CI host removes its board from the list.

**Result (2026-11-01). Done for the Nucleo-F767ZI; the board link waits on
W3.** W1 left one survivor, so W2 adds `[tool.renode]` only. There is no
`[tool.wokwi-cli]`: the Pico W left the list, and a row for a twin no board
uses is a pin nobody exercises.

- **`[tool.renode]`**, version `1.17.0`, upstream's own portable tarballs (the
  `[tool.arm-fvp]` / `[tool.ninja]` shape: we apply nothing, so no repack).
  `subdir = "renode_{version}-portable"` (the program stays beside its bundled
  .NET runtime), `front = ["renode"]` links it into `$NROS_HOME/bin`, and
  `smoke` runs `renode --version` and expects `Renode v1.17.0`.

  | host | asset | sha256 | floor (measured off the artifact) |
  |---|---|---|---|
  | linux-x86_64 | `renode-1.17.0.linux-portable.tar.gz` | `4ba7c68b...a5f` | glibc 2.29, glibcxx 3.4.26 |
  | linux-arm64 | `renode-1.17.0.linux-arm64-portable.tar.gz` | `e9051578...f1f` | glibc 2.34, glibcxx 3.4.26 |
  | macos-arm64 | none | | |

  Decision step applied: macOS has no portable archive upstream, only
  `renode-1.17.0.osx-arm64-portable.dmg`, a disk image no dist `install` here
  opens and nothing in this tree can measure or smoke. So the row carries the
  two Linux hosts, `nros setup` refuses on a mac with its no-dist message, and
  W4's chapter says the twin runs on Linux. Both CI hosts are Linux x86_64, so
  the board stays on the list.
- **`[zephyr_module.hal_stm32]`** moves from `lines = []` to
  `lines = ["3.7"]`, `needed_by = ["nucleo_f767zi"]`, `approx_mb = 639` (the
  spike's shallow checkout), and `west.yml`'s allowlist names it. Its revision
  is not stated anywhere: `west.yml` imports it from zephyr v3.7.0, so it is
  v3.7.0's own pin, `f1317150eac951fdd8259337a47cbbc4c2e6d335`.
- **Measured.** `nros setup --tool renode --dry-run` plans `prebuilt 1.17.0
  (dist linux-x86_64)`; `nros setup zephyr --dry-run` prices `hal_stm32 639 MB
  [3.7] nucleo_f767zi`. A real `nros setup --tool renode` into the store, then
  `renode --version` from `$NROS_HOME/bin` with an empty `HOME`, prints
  `Renode v1.17.0` and leaves that `HOME` empty. `check-dist-floors`,
  `check-smoke-or-reason`, `check-dist-or-reason` and
  `check-zephyr-module-allowlist` green. `check-dist-runtime-deps` over a store
  holding renode finds nothing undeclared for it: the program needs only the
  loader family and libstdc++, and the 11 GTK/X11 sonames belong to
  `renode-ui`, the GUI monitor a headless twin never opens (an upstream note).
- **Left for W3.** The board's `[board.*]` row, which names `renode` (and the
  Zephyr toolchain) in `packages` so `nros setup <board> --dry-run` prices the
  twin, does not exist yet: it is W3's, blocked on phase-522 W1. Until then the
  acceptance is met per tool (`--tool renode`), not per board. Also W3's: the
  `thumbv7em-none-eabi(hf)` Rust targets in `examples/zephyr/rust-toolchain.toml`.
  The pristine-container acceptance is W4's probe track.

**Result, Pico W (2026-11-01). Done; the board link waits on W3.** The W1
rerun brought the Pico W back, so W2 now adds the twin's client and the HAL.

- **`[tool.wokwi-cli]`**, version `0.29.1`, upstream's own binaries (we apply
  nothing, so no repack). Each asset is a bare executable, not an archive, so
  each dist carries an `install` (the `[tool.ninja]` shape) that puts it at
  `bin/wokwi-cli`; `front = ["bin/wokwi-cli"]` links it into `$NROS_HOME/bin`,
  and `smoke` runs `bin/wokwi-cli --version` and expects `0.29.1`. sha256s are
  the release's own `digest` fields; floors are measured off the binaries.

  | host | asset | sha256 | floor (measured off the artifact) |
  |---|---|---|---|
  | linux-x86_64 | `wokwi-cli-linuxstatic-x64` | `3c9d6da0...4258` | none: static-pie |
  | linux-arm64 | `wokwi-cli-linuxstatic-arm64` | `ef442aad...eeee` | none: static-pie |
  | macos-arm64 | `wokwi-cli-macos-arm64` | `94da96ee...3eb3d` | macOS 11.0 |
  | macos-x86_64 | `wokwi-cli-macos-x64` | `27642917...96cb3` | macOS 10.15 |

  Unlike Renode it is a cloud client: a run needs network access and a
  `WOKWI_CLI_TOKEN`, under the plan limits W1 recorded (free: 50 simulation
  minutes per rolling 30 days, 5 minutes per session, per user). The row
  comment says so. `--version` needs neither: it answers offline and writes
  nothing to `HOME`.
- **`[zephyr_module.hal_rpi_pico]`** is new (the module had no row at all):
  `lines = ["3.7"]`, `needed_by = ["rpi_pico"]`, `approx_mb = 11` (the spike's
  shallow checkout), and `west.yml`'s allowlist names it. Its revision is
  zephyr v3.7.0's own pin, `fba7162cc7bee06d0149622bbcaac4e41062d368`.
- **`thumbv6m-none-eabi`** in `examples/zephyr/rust-toolchain.toml` (and the
  root toolchain, `config/rust-targets.txt` and the index) landed with issue
  2206's fix, because `check-rust-targets-covered` requires it beside the new
  `nros_detect_rust_target()` arm.
- **Measured.** `nros setup --tool wokwi-cli --dry-run` plans `prebuilt 0.29.1
  (dist linux-x86_64)`; `nros setup zephyr --dry-run` prices `hal_rpi_pico
  11 MB [3.7] rpi_pico`. A real `nros setup --tool wokwi-cli` into the box
  store, then `$NROS_HOME/bin/wokwi-cli --version` under `env -i` with an empty
  `HOME`, prints `0.29.1 (0aa185144b92)` and leaves that `HOME` empty.
  `check-dist-floors`, `check-smoke-or-reason`, `check-dist-or-reason` and
  `check-zephyr-module-allowlist` green. One gap in the tooling, not the row:
  `measure-dist-floor.py` reads only tar and zip, so a bare-binary asset is
  measured with `--dir` over the downloaded file.
- **Left.** `socat` (the pty bridge) is already `[prereq.socat]` in the index;
  putting it in the probe container is W4's, with the track that uses it. The
  Pico W `[board.*]` row that names `wokwi-cli` in `packages` is W3's.

### W3 — Registry rows and board descriptors

- **Status:** DONE (2026-11-01, 3d90c236b2; the FVP model parameters 2026-11-16, cbbcf089a6)

After phase-522 W1 has landed the new registry fields. One row per surviving
board: `package`, `platform = "zephyr"`, `runs = "emulator"`, `emulator`
(`renode:nucleo_f767zi`, `renode:arduino_uno_r4_minima`, `wokwi:pi-pico-w`),
`hardware` (the bench board id), `cadence = "weekly"`, `breadth = "inherits
ZephyrQemuCortexM"`, the chapter and its anchors, `maintainers`. One descriptor
directory per board under `packages/boards/` with `nros-board.toml`
(`west_board`, `rust_target`, serial console node, RFC-0109 `stack = "os"`),
`package.xml`, and the Kconfig fragment the board needs (UART interrupt-driven
RX for the serial link, issue 0852). No crate.

- **Acceptance:** `check-board-registry` green; `nros board list` shows the
  three with status "Verified in emulator (weekly)" once W4's track has run,
  "Builds" before; the generated evidence page says breadth is inherited and
  names the witness.
- **Decision step:** if phase-522 W1 is not on `main` when W2 finishes, W3
  writes rows in the OLD schema (`tier = 3`, `execution_class = "cross-run"`)
  and the phase-522 migration carries them; it does not wait.

**Result (2026-11-01). Done for the Nucleo-F767ZI.** One row, one package.

- **Registry row** (`packages/boards/board-support.toml`):

  ```toml
  [[board]]
  crate = "nros-board-nucleo-f767zi-zephyr"
  board_keys = ["nucleo-f767zi-zephyr"]
  real_hardware = true
  book_flash = "getting-started/integration-zephyr.md#flash-a-real-board"
  runs = "emulator"
  emulator = "renode:nucleo_f767zi"
  hardware = "nucleo-f767zi"
  cadence = "manual"
  last_run = "2026-11-01"
  breadth = "inherits ZephyrQemuCortexM"
  maintainers = ["jerry73204"]
  ```

  Derived status: "Boots, manual (2026-11-01)". `cadence` is `manual` because
  the evidence is the W1 spike run plus the W3 rerun below, both by hand. It
  moves to `weekly` with `probe = ["renode-nucleo"]` when W4's generated
  track replays it. `breadth` inherits the Zephyr Cortex-M witness, not
  `witness`: the twin adds one smoke run on the family's code path and asserts
  no matrix of its own (RFC-0115 D4, RFC-0114 D11). The row has no
  `matrix_platform` because no `PlatformId` runs it, and a manual row may say
  that. The maintainer is named, so the row is not in the grandfather list.
  The plan above said `cadence = "weekly"`. That waits for W4's track, because
  the gate requires a `probe` track for `weekly`.
- **`book_run` is W4's.** The grammar requires `book_run` on a row that runs,
  unless `real_hardware = true`. The Nucleo is flashed silicon, so the row
  states that and names the existing "Flash a real board" section of the
  Zephyr chapter (it already used `nucleo_f767zi` as its example). That is the
  least-scope legal option. The twin's "Run" section comes with W4's chapter,
  and that commit adds `book_run`. A run block written now would be an
  unprobed command. One sentence of that section changed: it said nano-ros
  ships no Zephyr hardware board.
- **Package** `packages/boards/nros-board-nucleo-f767zi-zephyr/`:
  `nros-board.toml` (`west_board = "nucleo_f767zi"`,
  `rust_target = "thumbv7em-none-eabihf"`, `stack = "os"`,
  `links = ["serial", "tcp", "udp"]`, `zephyr_line = "3.7"`), `package.xml`,
  `prj.conf` (the spike's serial set plus the POSIX half of `prj-zenoh.conf`,
  so a serial image names no `os_config`), and
  `boards/nucleo_f767zi.overlay` (console on USART6, zenoh on USART3). The
  board key also joins `BOARD_KEYS`, `BOARD_PATHS`, the zephyr framework
  table and issue 1435's refused set. `[board.nucleo-f767zi-zephyr]` in
  `nros-sdk-index.toml` names `zephyr-sdk` and `renode`.
  `examples/zephyr/rust-toolchain.toml` gains `thumbv7em-none-eabi(hf)`.
  `nros_detect_rust_target()` already had the Cortex-M7 arm.
- **Knobs: not in `[knobs]`, issue 2194.** The descriptor cannot state the
  four RAM knobs. Its `[knobs]` schema has no field for them, and the Zephyr
  leaf road has no board knob rung. A prompt-less knob in `prj.conf` is a
  configure error. So the descriptor header records the numbers and the
  ethernet heap's shortfall: 32 KiB against a 39,728-byte peak plus floor.
  An image states `[image.<id>.knobs.entity] max_large_subscribers = 0`.
  **Since issue 2194 (resolved):** the descriptor's `[knobs.zenoh]` states
  it and every road carries it below the image's own knobs, so no image
  restates it. The ethernet image's three extra knobs stay per image: they
  pay for the IP stack the serial image does not build.
- **Two leaf-road defects, fixed here because the build needed them.** (1) A
  leaf image got its board package's Kconfig (issue 1782) but not its
  devicetree overlay. A nucleo image built with the console and the zenoh link
  on one UART. `nros ws leaf-system` now prints `NROS_LEAF_DTC_OVERLAY` and
  the module hook adds it to `EXTRA_DTC_OVERLAY_FILE`. (2) The board facts
  resolver reads `NROS_LEAF_IMAGE_ID`, which nothing on the Zephyr leaf road
  set. So a leaf whose images name two boards failed with "deploys ...
  resolve DIFFERENTLY", even with `-DNROS_IMAGE` given. The image hook now
  sets it.
- **Build proof.** A copy of `examples/zephyr/c/talker`
  (`tmp/w3-nucleo/talker`, untracked) with one image added:

  ```toml
  [image.nucleo_serial]
  board = "nucleo-f767zi-zephyr"
  rmw = "zenoh"
  locator = "serial/serial@40004800#baudrate=115200"

  [image.nucleo_serial.knobs.zenoh]
  max_large_subscribers = 0
  ```

  `west build -b nucleo_f767zi <leaf> -- -DNROS_IMAGE=nucleo_serial
  -DZEPHYR_EXTRA_MODULES=<repo>;<hal_stm32>` passed no conf file and no
  overlay. The `hal_stm32` path is there only because this box's workspace
  manifest predates W2. The merge order was the leaf's `prj.conf`, the
  board's `prj.conf`, then the rendered image. The overlay came from the board
  package, and the console is `&usart6`. RAM was 351,936 B (89.50 %), the
  spike's number to the byte. FLASH was 522,088 B. That ELF (sha256
  `a66df2b7...0228`) booted in Renode 1.17.0 through the spike's
  `run-serial.sh`. `ros2 topic echo` printed `data: 'Hello World: 1'`, so the
  run PASSED.
- **`nros setup nucleo-f767zi-zephyr --dry-run`** prices `hal_stm32 639 MB
  [3.7] nucleo_f767zi`, `rust target thumbv7em-none-eabihf`, `zephyr-sdk` and
  `renode present 1.17.0`.
- **Left for W4.** The `renode-nucleo` track, `probe` plus `cadence = "weekly"`
  on the row, `book_run`, the chapter, and an ethernet image. The ethernet
  image needs an `os_config` that turns the IP stack back on, since this
  board's `prj.conf` is serial-shaped. It also needs its heap measured first,
  see issue 2194. The Nucleo's `nros board list` status reads "Boots, manual"
  until then, not "Builds".

**Result, Pico W (2026-11-02). Done.** One row, one package, the Nucleo's
shape.

- **Registry row** (`packages/boards/board-support.toml`):

  ```toml
  [[board]]
  crate = "nros-board-rpi-pico-w-zephyr"
  board_keys = ["rpi-pico-w-zephyr"]
  real_hardware = true
  book_flash = "getting-started/integration-zephyr.md#flash-a-real-board"
  runs = "emulator"
  hardware = "rpi-pico-w"
  cadence = "manual"
  last_run = "2026-11-01"
  breadth = "inherits ZephyrQemuCortexM"
  maintainers = ["jerry73204"]
  ```

  The emulator is not typed in the row. Since phase-528 W2 (RFC-0118 D4) the
  generator reads it from the descriptor, `[board.run] emulator =
  "wokwi:pi-pico-w"`. No grammar change: `wokwi` was already one of
  `EMULATOR_KINDS` in both the descriptor schema (`board_descriptor.rs`) and
  the registry library (`scripts/lib/board_registry.py`). Derived status:
  "Boots, manual (2026-11-01)". `last_run` is the W1 rerun's date, a
  maintainer decision. The W3 rerun below was on 2026-11-02. `breadth`
  inherits ZephyrQemuCortexM, the one Cortex-M `PlatformId` on Zephyr. The
  RP2040's Cortex-M0+ runs the same family code path, with the Rust lane on
  thumbv6m since issue 2206. The twin adds one smoke run and no matrix. The
  maintainer is named, so the row is not in the grandfather list. The book
  has no Pico or UF2 section, so `book_flash` names the Zephyr chapter's
  "Flash a real board" section, like the Nucleo's. That section's sentence
  naming the one hardware board now names both. `book_run` is W4's.
- **Package** `packages/boards/nros-board-rpi-pico-w-zephyr/`:
  `nros-board.toml` (`west_board = "rpi_pico/rp2040/w"`,
  `rust_target = "thumbv6m-none-eabi"`, `stack = "os"`, `links = ["serial"]`,
  `zephyr_line = "3.7"`, `[board.run] emulator = "wokwi:pi-pico-w"`, and
  phase-529 W1's `[board.flash] method = "west"` and `[board.console] kind =
  "serial"`, as the Nucleo states them),
  `package.xml`, `prj.conf` (the Nucleo's serial set plus
  `CONFIG_TICKLESS_KERNEL=n`), and `boards/rpi_pico_rp2040_w.overlay`
  (console and shell on UART1, GP4/GP5 with `i2c0` off; zenoh keeps UART0).
  The overlay name is the flattened west board id, and a unit test in
  `leaf_system.rs` now holds that for a qualified HWMv2 id. The board key
  joins `BOARD_KEYS`, `BOARD_PATHS`, the zephyr framework table and issue
  1435's refused set. `[board.rpi-pico-w-zephyr]` in `nros-sdk-index.toml`
  names `zephyr-sdk` and `wokwi-cli`.
- **Knobs: per image, issue 2194.** 2194 was still open, so the five RAM knobs
  were in the descriptor header, not `[knobs]`. **Since 2194 (resolved) they
  are the descriptor's `[knobs]`, and no image restates them.** An image
  stated them:

  ```toml
  [image.<id>.knobs.zenoh]
  max_large_subscribers = 0
  max_subscribers = 1
  service_buffer_size = 1024
  max_queryables = 1

  [image.<id>.knobs.zephyr]
  heap_size = 32768
  ```

  The 32 KiB heap carries the Nucleo ethernet image's caveat: it is below the
  talker's 15,152-byte peak plus the 24,576-byte floor. Measure the boot
  report before W4's chapter states it.
- **Build proof.** A copy of `examples/zephyr/c/talker` (`tmp/w3p/talker`,
  untracked) with one image added, `[image.picow_serial] board =
  "rpi-pico-w-zephyr"`, `rmw = "zenoh"`, `locator =
  "serial/uart@40034000#baudrate=115200"`, plus the knobs above.
  `west build -b rpi_pico/rp2040/w <leaf> -- -DNROS_IMAGE=picow_serial
  -DZEPHYR_EXTRA_MODULES=<repo>;<hal_rpi_pico>` passed no conf file and no
  overlay. The `hal_rpi_pico` path is there only because this box's workspace
  manifest predates W2. The merge order was the leaf's `prj.conf`, the
  board's `prj.conf`, then the rendered image. The overlay came from the board
  package. `zephyr.dts` has the console on `&uart1`, and `.config` has
  `TICKLESS_KERNEL` unset and the five knobs at the stated values. RAM was
  254,888 B (94.29 %), the number issue 2206's fix measured. FLASH was
  524,156 B. No spike patch and no atomic shim. Rebuilt after a rebase onto
  later main: RAM the same, FLASH 524,780 B.
- **Boot proof.** That ELF (sha256 `34b5116e...7860`) ran in Wokwi through
  the spike's `run-wokwi-serial.sh` (`wokwi-cli` 0.29.1, `socat` pty,
  `rmw_zenohd` on the `serial/` locator). The first sample came 10 s after
  the start. `ros2 topic echo` printed `data: 'Hello World: 1'` through
  `'Hello World: 11'`, so the run PASSED. One run, about 1.5 of the free
  plan's 50 monthly minutes.
- **`nros setup rpi-pico-w-zephyr --dry-run`** prices `hal_rpi_pico 11 MB
  [3.7] rpi_pico`, `rust target thumbv6m-none-eabi`, `zephyr-sdk` and
  `wokwi-cli present 0.29.1`.
- **Left for W4.** The `wokwi-pico` track (with a `WOKWI_CLI_TOKEN`
  repository secret, schedule and dispatch only), then `probe` plus
  `cadence = "weekly"` on the row, `book_run`, and the chapter. A Pico or UF2
  flash section could replace `book_flash` then. Also the heap measurement
  above. (Moving the knobs into `[knobs]` is done: issue 2194.)

#### W3 addition — an FVP's model parameters (issue 2629, 2026-11-16)

**Done.** The Autoware safety island (GH #4007) booted its `fvp-aemv8r-smp`
image with model parameters that no row could state. It passed them through
`ARMFVP_EXTRA_FLAGS` and read `build.ninja` back for the run command. The
design is RFC-0118 D4a (and RFC-0115 Amendment 2), approved by the
maintainer:

- **Board.** `[board.run.fvp] params` in the board's descriptor holds what
  every image needs. `fvp-aemv8r-smp` states the SMSC 91C111 enable and its
  promiscuous mode.
- **Image.** `[image.<id>.run] nic = { tap = "<dev>" }` now also works under
  an FVP: it lowers to the model's host-bridge TAP mode. `{ bridge = … }` is
  refused there. `[image.<id>.run.fvp] params` holds the parameters an image
  chooses (a UART capture file). Only an `fvp:` board reads them, and any
  other board refuses them.
- **One carrier.** `nros build`'s west road passes all of them, in that
  order, to Zephyr's `armfvp.cmake` as `-DARMFVP_EXTRA_FLAGS`. Both
  `west build -t run` and `nros run` run the `run_armfvp` target it writes,
  and the fvp runner adds no parameter of its own. They are bound at
  configure, so changing one re-configures the image.
- **Acceptance:** `nros-orchestration-ir`'s three `fvp` tests,
  `an_fvp_image_hands_its_model_parameters_to_the_configure` (CLI), and
  `the_runner_adds_no_model_flag_of_its_own` (`nros_runner_fvp`). A real
  configure's `run_armfvp` line carries the parameters (issue 2629's
  Resolution has the measurement).

### W4 — Probe tracks and serial-first chapters

- **Status:** OPEN (W4a done 2026-11-02, c25eca840e; W4b's Nucleo half done 2026-11-05, e4800f0161; the ethernet follow-up is open)

Generate the tracks `renode-uno-r4`, `renode-nucleo`, `wokwi-pico` from the
registry (RFC-0114 D12): the `weekly.yml` matrix rows, the
`run-bootstrap-probe.sh` lookup, and the issue 2169 run-command rows. Write one
getting-started chapter per board in RFC-0116 D5's serial-first shape: setup
(`nros setup <board>`), scaffold (the single-package front door, RFC-0116 D6),
build, run in the twin (`nros run`), expected output (`probe-expect`), then the
bench flash section carrying the issue 2176 "unverified" sentence until W5.
The Nucleo chapter gets an ethernet section after the serial one. Each twin
smoke cell (boot, link up, one message heard) joins the matrix through the
generator.

- **Acceptance:** `just probe <track>` passes in a pristine `ros:humble`
  container for each surviving board; the weekly workflow lists the tracks; the
  2169 test has a row per chapter; `check-board-registry` and
  `check-book-board-run-sections` green with no hand-typed board fact outside
  the registry.
- **Decision step:** a track that passes by hand and fails in the container
  for a reason in the emulator (display, licence check, network namespace) is
  an issue against W2's row, not a reason to mark the track manual.
- **Run commands (2026-11-01).** The chapter's run line is `nros run` in the
  twin and `nros flash --monitor` on the bench (RFC-0118 D2). The twin is
  driven by an `nros_runner_renode` package written against the runner
  contract (RFC-0119, phase-528), not by a special case in the CLI, and the
  bench run uses phase-529's verbs.
- **Split (maintainer decision, 2026-11-02).** The run line above needs
  `nros run` and runner packages (phase-528 W1/W3/W4) and the bench verbs
  (phase-529), none of which exist yet (`nros run` is still a reserved verb).
  So W4 is two items. **W4a** is everything that needs no `nros run`: the two
  twin probe tracks, generated from the registry, and the cadence question.
  **W4b** is the chapters, `book_run` on both rows, the issue 2169 rows, and
  switching each track's emulator script to `nros run` with the runner
  packages; it waits on phase-528 W1/W3/W4 and phase-529.

**Result, W4a (2026-11-02). Done; cadence stays manual.** Two tracks,
`renode-nucleo` and `wokwi-pico` (`renode-uno-r4` left with the UNO R4 in W1).

- **The registry is the one input.** Each track is a `[[probe]]` row with a
  new `twin` field (the board key) plus the image's `twin_locator` and
  `twin_knobs` (the RAM knobs stayed per image until issue 2194; since it
  resolved they are the descriptors' `[knobs]` and the generator refuses
  `twin_knobs`).
  `scripts/gen-board-support.py` reads the board's descriptor for the rest and
  writes it into `scripts/probe/probe-tracks.json`: the west board,
  `[board.run] emulator`, the twin's wiring, and the HAL module, which is the
  index's `[zephyr_module.*]` row whose `needed_by` names the board on its
  Zephyr line. `weekly.yml` lists both tracks through the existing
  `--weekly` read, and `run-bootstrap-probe.sh` gets the facts from
  `probe-track.py --twin <track>`. No board fact is typed outside the
  registry and the descriptors. The generator refuses a twin whose board
  states no wiring for its emulator kind (self-tested).
- **The twin's wiring is a descriptor fact**, in a runner sub-table like
  `[board.run.qemu]`: `[board.run.renode] link = "usart3"`, `console =
  "usart6"` (the platform is the machine word, `platforms/boards/<m>.repl`),
  and `[board.run.wokwi] link = ["GP0", "GP1"]` (the diagram part is
  `board-<machine>`). Both refuse a mismatched emulator kind, and Wokwi
  refuses a link that is not two pins (`board_descriptor.rs`, unit-tested).
  Phase-528's runner packages read the same tables.
- **What a track runs**, in a pristine `ros:humble` container on the installed
  track: installation.md's install of the release asset, then the Zephyr
  chapter's setup blocks, now also tagged `variant=zephyr-twin` (host
  prerequisites, `nros setup <board> --rmw zenoh`, the west workspace with the
  board's HAL added to the allowlist; both by substitution, so a chapter edit
  fails extraction rather than probing something else). Then the probe's own
  `scripts/probe/verify-installed-twin.sh`: `nros setup board <key>
  --zephyr-workspace`, `nros new twin_app --platform zephyr --lang c`, the
  track's `[image.twin]` appended, `west build -b <west_board>` through the
  leaf road, then `scripts/probe/twin/smoke.sh`: the twin up with its link on
  a host pty, ROS's `rmw_zenohd` listening on that pty as `serial/`, the twin
  started, and `ros2 topic echo --no-daemon /chatter` asserted through
  `nros_probe_run_expect` (the chapter run steps' helper) until it prints
  `data: 'Hello World:`. Then the platform checks (no checkout appeared, `nros
  board show` prints a status word).
- **One script per emulator kind**, picked by `[board.run] emulator`:
  `scripts/probe/twin/renode.sh` (Renode makes the pty itself, its `HOME` is
  the run dir) and `scripts/probe/twin/wokwi.sh` (`wokwi-cli -q
  --interactive` with `socat` making the pty, as in W1's rerun). Each defines
  the same four functions (`nros_twin_up`, `_start`, `_down`, `_console`) and
  nothing a runner would not; W4b replaces them with `nros run`. `socat` comes
  from `[prereq.socat]` through `scripts/sdk/prereq-packages.py`, installed by
  the harness's container shim, and only for the kind that needs it.
- **The Wokwi token.** `weekly.yml` passes
  `secrets.WOKWI_CLI_TOKEN` to the step, and the harness passes it into the
  `wokwi-pico` container by name (`-e WOKWI_CLI_TOKEN`), never as a value in
  an argv. The workflow is schedule and dispatch only, so a fork pull request
  never needs it. Without it the harness stops before any asset build:
  `probe: [UNMET PRECONDITION] track wokwi-pico boots rpi-pico-w-zephyr in
  wokwi:pi-pico-w, which needs WOKWI_CLI_TOKEN in the environment`, exit 1, a
  failure and not a skip. The repository secret is the maintainer's to add.
  (Superseded, next item.)
- **Wokwi out of CI (maintainer ruling 2026-11-02).** The free plan's 50
  simulation minutes ran out, and a metered hosted simulator in a weekly lane
  goes red whenever the quota does. So the `wokwi-pico` `[[probe]]` row is
  `weekly = false`, `weekly.yml` no longer passes
  `secrets.WOKWI_CLI_TOKEN`, and no repository secret is needed. Everything a
  user needs stays: `[tool.wokwi-cli]`, the board's `emulator =
  "wokwi:pi-pico-w"`, `scripts/probe/twin/wokwi.sh` and `just probe
  wokwi-pico`, which a user runs with their own token. The precondition
  message above is unchanged and still what a token-less local run prints.
  Per-push drift is still checked without it: `check-book-probe-tracks`
  extracts both tracks (`PROBE_EXTRACT_ONLY` skips the precondition).
- **Measured, and what could not be.** The probe container cannot run from the
  `ros2` distrobox: the box has no `docker` client, the host's
  `/run/host/usr/bin/docker` needs a newer glibc (`GLIBC_ABI_DT_RELR`), and
  the socket is `root:991`, a group the box user is not in. So neither track
  has run in a pristine container yet; its first container run is the weekly
  lane's. What ran instead, in the box against the checkout's `nros` and the
  box's 3.7 workspace (`tmp/w4a/box-twin.sh`, untracked): the same
  `nros_twin_build` and `nros_twin_hear` functions, with the HAL passed as an
  extra module because that workspace's manifest predates W2.
  - `renode-nucleo`: RAM 351,936 B (89.50 %), FLASH 523,760 B; Renode
    console `Publishing: 'Hello World: 1'`, and `ros2 topic echo` printed
    `data: 'Hello World: 2'`. PASS.
  - `wokwi-pico`: RAM 254,888 B (94.29 %); `data: 'Hello World: 1'`. PASS on
    the second session. The first failed in `ros2 topic echo` itself: without
    `--no-daemon` it asked an older ros2 daemon in the box (issue 1333's
    shape), so the echo now passes the flag. Two sessions, a few of the free
    plan's 50 monthly minutes.
  - Without the token, the harness fails with the precondition above.
- **Cadence: manual, both rows.** The gate refuses `cadence = "weekly"`
  twice over: an automated cadence needs a Runtime cell on the row's
  `matrix_platform`, and these rows have none because no `PlatformId` runs
  them; and "Verified" needs two maintainers where each row names one. So
  `probe` and `weekly` are not set; the tracks link to their rows through the
  `[[probe]]` `row` field, and the evidence pages list them. Moving to weekly
  takes either a `PlatformId` for the twins (with the smoke cell) or a
  predicate change that counts a weekly twin track as the asserting run, plus
  a second maintainer, and a first green run in the weekly lane. Ruled
  2026-11-03: the `PlatformId` route, for the Nucleo only (W4c).
- **No smoke cells.** A matrix cell is keyed on a `PlatformId`, and the twins
  have none (a new one is about 67 references, the reason phase-385 deferred
  the MPS3 cell). Borrowing `ZephyrQemuCortexM` would claim a run the cell
  does not make, so no cell was added. The track is the twin's smoke run.
- **W4b needs:** `nros run` with `nros_runner_renode` and a Wokwi runner
  (phase-528 W1/W3/W4) reading `[board.run.renode]` / `[board.run.wokwi]`;
  the two chapters in RFC-0116 D5's shape with `book_run`, replacing the
  `zephyr-twin` reuse of the native_sim setup blocks and the probe-owned
  build and run; the issue 2169 rows; the bench verbs (phase-529); and the
  heap measurement W3 left (the knobs are the descriptors' `[knobs]` since
  issue 2194).

**Result, W4b (2026-11-05). Split: the Nucleo-F767ZI half done; the Pico W
half open.**

- **The run path was decided by measurement: a `renode` runner, not west.**
  `nros run` on the Nucleo talker (`nros new talker --board
  nucleo-f767zi-zephyr --lang c`, serial locator) resolved to the `west`
  runner (`WEST_EMULATORS` held `renode`), and the runner refused after the
  build: "the west build declares no `run_<emulator>` target", exit 2. The
  cause is Zephyr's: 3.7's `boards/st/nucleo_f767zi/board.cmake` includes
  only `openocd.board.cmake` and `jlink.board.cmake`, so the build's
  `build.ninja` has no `run_renode` edge (measured: zero `build run_` lines
  beyond the phony `run`). A board that does declare one boots Zephyr's own
  `.resc`, which puts no UART on a host pty, so west could not carry the
  link even then. So `renode` left `WEST_EMULATORS`, and a Renode twin goes
  to `nros_runner_renode` (`packages/runners/nros_runner_renode`, RFC-0119
  D6) on every road. The resolver hands it the descriptor's
  `[board.run.renode]` as the plan's `link` and `console` args, and
  `tools.renode` from `nros locate tool renode`'s ladder (no second spelling
  of where Renode is). The runner writes the `.resc` (W1's pattern: the
  machine, `CreateUartPtyTerminal` for the link, the console UART into a
  file, the ELF), starts Renode paused, reports `nros-runner: link <pty>`,
  waits the same 2 s settle the qemu runner does for the router nros starts
  on the pty, starts the simulation over the monitor port, and streams the
  console file to stdout. `nros build` prints `nros run <image>` as the
  twin's next step (`run in the Renode twin`).
- **Measured, box tree, checkout CLI, the box's 3.7 workspace.** `nros run
  --expect 'Publishing:'`: `*** Booting Zephyr OS build v3.7.0 ***`, then
  `Publishing: 'Hello World: 1'`, matched after 8.4 s. With `nros run`
  kept running, `ros2 topic echo /chatter --qos-reliability best_effort`
  (RMW zenoh, no configuration: the router also listens on the default
  locator) printed `data: 'Hello World: 28'` to `30`. RAM 351,936 B
  (89.50 %), FLASH 526,280 B.
- **The chapter**, `book/src/getting-started/nucleo-f767zi.md`, under the
  Zephyr chapter in `SUMMARY.md`, in RFC-0116 D5's shape: host tools, `nros
  setup nucleo-f767zi-zephyr --rmw zenoh` (the Zephyr SDK and Renode), a 3.7
  west workspace with `hal_stm32` in the allowlist, `nros setup board ...
  --zephyr-workspace .` (issue 2185's patch set), `nros new --board`, the
  serial `locator` line, `nros run --expect` (which configures and builds), `nros run` kept,
  `ros2 topic echo`, each with its `probe-expect` block; then the ethernet
  paragraph and the flash section with issue 2176's "Not replayed" sentence.
  The Zephyr chapter's "their own chapters are still to come" now links it.
- **Registry.** The Nucleo row names `book_run =
  "getting-started/nucleo-f767zi.md#run-in-the-twin"` and moves `book_flash`
  to the same chapter. Cadence stays `manual` with one maintainer (ruling
  2026-11-04). The `renode-nucleo` track now replays that chapter (variant
  `""`); it keeps `twin` because `nros_tests::renode` reads the twin facts.
  A twin track whose chapter is its row's `book_run` chapter is marked
  `chapter_run` by the generator: the harness then verifies it like any
  platform chapter (`verify-installed-platform.sh`) instead of running the
  twin smoke script, and it is an issue 2169 row (`PROBE_BOOT_ROWS` gains
  `("nucleo-f767zi.md", "", "nucleo-f767zi-zephyr")`). The 2169 test
  compares a Renode twin through the verb: the printed run command must be
  `nros run`, the line the chapter boots. `wokwi-pico` is unchanged (no
  `book_run`, still the Zephyr chapter's setup plus `smoke.sh`).
- **What still uses `scripts/probe/twin/renode.sh`:** the test harness's
  launcher (`nros_tests::renode`, W4c's cell) only. It moves to `nros run
  --plan` with phase-528 W5, and the script goes then; until then the
  `.resc` is spelled in the runner and in that script.
- **The probe, run in the box.** The container still cannot run from the
  box (W4a's finding), so the chapter's own blocks ran through
  `extract-book-steps.py --track installed` in the box
  (`tmp/w4b/box-probe.sh`, untracked) with box substitutions only: the
  `sudo apt-get` and `pip3` lines become no-ops, the west workspace is the
  box's 3.7 one, and `nros setup` tolerates one box defect (the Zephyr SDK's
  host-tools step needs `file(1)`, which the box lacks). Steps 30 to 70
  passed; step 70 printed `data: 'Hello World: 4'`. Negative control: the
  same run with the step 70 expected line changed to `data: 'Goodbye
  World:` FAILED (`PROBE FAIL: step 70 did not print its documented output
  within 120s`). The pristine-container run is the weekly lane's.
- **Ethernet: a follow-up, not in the chapter.** W1 reached a router over
  the ETH MAC, but through a host tap bridged to a Renode switch inside a
  rootless network namespace (`CAP_NET_ADMIN`); the runner sets up no
  network, and the descriptor header records the ethernet image's heap as
  below the talker's boot peak. Not re-measured here. The chapter says so in
  its ethernet section.
- **The Pico W half stays open.** Its chapter, `book_run` and runner wait on
  issue 2230 (no Wokwi runner package), and nothing here can verify it:
  Wokwi is out of CI and the free plan's minutes are gone, so no Wokwi run
  was made.
- **Superseded by ruling 2026-11-06 (not done).** The Pico W half closes
  without its chapter, `book_run` or runner: Wokwi is no twin any more (see
  "Ruling 2026-11-06"), so the Pico W has no `nros run` road to write and
  issue 2230 is `wontfix`. The board keeps no twin; its bench run is
  W5's, which stays deferred.

### Ruling 2026-11-06: a twin is free and open source

Maintainer ruling, recorded as RFC-0115 Amendment 1 and issue
[#2283](../issues/archived/2283-wokwi-demoted-to-community.md). Wokwi is a paid
hosted service, and nano-ros gives it no first-class support. A board's
emulator twin must be free and open source (QEMU, Renode); a paid hosted
simulator can never be a board's twin, runner, probe track or SDK-index tool.

What it changed in this phase's output:

- `rpi-pico-w-zephyr` states no `[board.run]` and flashes by UF2; its
  registry row is `runs = "none"`, with no `cadence` or `last_run`, one maintainer: the
  2026-11-01 Wokwi run is history, not evidence, so the board page reads
  "Not supported" until W5's bench run (maintainer decision 2026-11-06).
- Removed: the `wokwi-pico` `[[probe]]` row and `scripts/probe/twin/wokwi.sh`
  (W4a), `[tool.wokwi-cli]` and its place in the Pico W setup set (W2),
  `[board.run.wokwi]` and the `wokwi` emulator kind (W4a), and the resolver's
  `RUNNERLESS_EMULATORS` table with the `check-board-runner-resolves`
  exemption (W4b).
- W4b's Pico W half: superseded, not done (above). W0 and W5 stay deferred.
- The W1 Wokwi logs (`data/phase-524-w1-wokwi-pico*.log`) and the W1 to W4a
  results below stay as dated history.
- Acceptance's "each of the three purposes has a board it can replay in the
  twin" no longer holds for field solutions: no free emulator boots the
  Pico W today (no RP2040 in Renode 1.17.0, none in QEMU).

### W4c — A `PlatformId` and a Renode smoke cell for the Nucleo

- **Status:** DONE (2026-11-04, 09fe37368c)

Maintainer ruling 2026-11-03 (RFC-0115 D4 "Breadth"): the Nucleo-F767ZI's
status word is earned by a Runtime cell on its OWN platform, not by
borrowing `ZephyrQemuCortexM` and not by counting the weekly probe track as
the asserting run. The Pico W gets none of this: its twin is Wokwi, which is
user-run and never in CI, so its row stays manual.

- **`PlatformId::ZephyrNucleoF767zi`.** The variant and every table keyed on
  it (phase-385 counted about 67 references for a new platform; take the
  sweep from `check-board-registry`'s platform set and the matrix tables, not
  from that number). Family `zephyr`, triple `thumbv7em-none-eabihf`, board
  `nucleo-f767zi-zephyr`.
- **A Renode launcher in `nros-tests`**, beside `qemu.rs`: boot an ELF in
  the descriptor's `[board.run.renode]` machine, bridge the zenoh UART's pty
  to the router's `serial/` locator, read the console UART. One spelling of
  "where is renode" (`nros locate`, the store path the index pins), and a
  missing Renode is `unmet!`, never a skip (issue 1758). W4b's `nros run`
  runner may later replace it; until then this is the one place a test
  starts Renode.
- **One smoke cell** in `matrix::CELLS`: the C serial talker on the new
  platform, heard by a host listener over the router (RFC-0115 D4: boots,
  link up, one message). Its `fixtures.toml` row builds the W3 serial image
  through the leaf road, with no per-image knobs (the descriptor's
  `[knobs]`, issue 2194). Lane: whichever lane the cell's coordinate lands
  in, built by that lane (`check-lane-contracts`); never a merge-gating one,
  since it needs a cross build and Renode.
- **Renode in the runner image**, generated from `[tool.renode]` by
  `runner-container.sh` (issues 1457/1482: an image fix, never a host
  install). Linux x86_64 floor glibc 2.29, measured in W2.
- **Registry row.** `matrix_platform = "ZephyrNucleoF767zi"`, `probe =
  ["renode-nucleo"]`, and the automated cadence its cell's lane runs at
  (weekly, or daily if the cell joins the nightly), replacing `manual` and
  `last_run`. A second name in `maintainers`, or the row stays manual: D10
  refuses "Verified" with one.
- **Acceptance:** the cell passes in its lane on a fresh fixture build;
  removing Renode from the runner image turns it red as an unmet
  precondition, not a skip; the evidence page reads "Verified in emulator
  (<cadence>)"; `check-board-registry` green with the row automated.
- **Blocked on:** disk on the build host (`/mnt/wd` full on 2026-11-02/03);
  a second maintainer for the row change only.

**Result (2026-11-04). Done.** The row keeps `cadence = "manual"` by ruling
(below), so no cadence flip is part of this item.

- **`PlatformId::ZephyrNucleoF767zi`**, index 7 (the gap ~~`Esp32Qemu`~~
  left: a platform that bakes needs a low index, `domain_of` runs out at 11,
  and taking the gap moves no band), fixture token `zephyr-nucleo-f767zi`
  (its own, for the reason `zephyr-cortex-m` has one: the row spells the same
  `dir`, `lang` and `rmw` as the native_sim and mps2 talker rows), `just`
  module `zephyr`. The sweep came from the compiler (the exhaustive matches:
  `matrix.rs`, `dds_isolation.rs`) and the gates that key on the platform
  set (`check-interop-verdicts`' `BOARD_IMAGES` / `BOARD_SCOPES`, the
  `ci_lane` lane table, the registry's platform set), not from phase-385's
  estimate: about a dozen references, because most platform tables are
  derived from `PlatformId` or the cell table since phase-522.
- **The launcher, `nros_tests::renode`**, beside `qemu.rs`, restates no
  board fact and no Renode command: Renode is `nros locate tool renode` (a
  new arm of the verb: `$NROS_RENODE`, then the store at the pinned
  `[tool.renode]`, no `$PATH` rung, a named path that is not a file refused),
  the machine and UARTs are the twin track's facts (`probe-track.py --twin
  renode-nucleo`, the registry row plus `[board.run.renode]`), and the boot
  is `scripts/probe/twin/renode.sh`'s four functions, called through `bash`.
  `renode.sh` now asks `nros locate tool renode` too (it asked `command -v
  renode`), so the probe track and the cell find Renode the same way. A
  missing Renode is `unmet!` naming `nros setup --tool renode`.
- **The cell**, `(ZephyrNucleoF767zi, C, Zenoh, Pubsub, Example)`,
  `packages/testing/nros-tests/tests/zephyr_renode_twin.rs`: the router listens on the twin's link pty
  (`serial/`) and on `port_of(ZephyrNucleoF767zi, C, Pubsub)` = 9900, the host
  Rust listener connects there, Renode starts, and the cell asserts the
  listener heard a sample and the console (USART6) printed `Publishing:`.
  Its fixture row is a west row over `examples/zephyr/c/talker`'s new
  `[image.nucleo_serial]` (the `[image.twin]` the probe track adds), leaf
  road, no knobs; the native listener row `serves` the cell's coordinate.
  Lane: tier 2 and the tier-2 nightly (a new platform value enters both
  covers: tier 2 11 / 10 -> 12 / 11 cells / coordinates, nightly 45 / 39 ->
  46 / 40), neither merge-gating.
- **Renode on the runner: from the store, not an image layer.** The item said
  "in the runner image"; the image's own rule (`runner-container.sh`: root-only
  things are baked, user-writable things persist in the volumes `nros setup`
  fills) and `check-one-producer-per-tool` (an indexed tool has one producer,
  `nros setup --tool`) both say otherwise, and `[tool.renode]` has no `system`
  rows to bake. So `just zephyr setup`, which every Zephyr lane runs first,
  now runs `nros setup --tool renode`, the way the scope's QEMU board gets its
  emulator. Removing Renode from the store volume (or naming a missing
  `$NROS_RENODE`) is what turns the cell red as an unmet precondition.
- **Registry row:** `matrix_platform = "ZephyrNucleoF767zi"`, `probe =
  ["renode-nucleo"]`, still `cadence = "manual"` with `last_run`. Maintainer
  ruling 2026-11-04: the row keeps ONE maintainer for now, so it stays
  manual; an automated cadence earns "Verified", which D10 refuses with one
  maintainer. The flip to `weekly` (the track) or `daily` waits on a second
  maintainer by that ruling; it is not an open ask of this phase.
- **Measured in the `ros2` distrobox** (`build-nucleo-f767zi-c-talker-serial`
  through `just zephyr build-fixtures` narrowed to the cell's coordinate):
  RAM 351,936 B (89.50 %), FLASH 526,280 B (25.09 %). Cell, run under
  `NROS_TEST_COORDS=zephyr-nucleo-f767zi,c,zenoh` (the lane shape): PASS in
  7.8 s, console `*** Booting Zephyr OS build v3.7.0 ***` then `Publishing:
  'Hello World: 1'`, and the host listener heard it. Mutation:
  `NROS_RENODE=/nonexistent/renode` turns it red in 9 ms as an `[UNMET
  PRECONDITION]` quoting `nros locate tool renode`'s refusal (the named path
  is not a file), not a skip.
- **A run-side `serves` gap, fixed.** The first narrowed run SKIPPED the cell:
  the lane BUILT the host listener (its row `serves` the cell's coordinate,
  issue 2139) but the row-keyed resolver (`require_prebuilt_row_binary_in`)
  asked the lane about the row's own coordinate only. It now asks
  `lane::require_row_in_lane_within`, which reads the same `serves` field the
  build does. The existing `native-rust-talker` peer of the Cortex-M idle-wake
  cell had the same gap, hidden because every lane that selects that cell
  also selects `linux,rust,zenoh`. The box's 3.7 workspace manifest predated W2, so its copy of
  `west.yml` was refreshed (the `hal_stm32` checkout was already at the pin);
  a fresh `just zephyr setup` writes it that way.

**Handed to phase-466 (maintainer ruling 2026-11-04).** The cell's first green
run in its scheduled lane is phase-466's work, not this phase's, and its owner
takes it from here. State at the handover: the first tier-2 nightly after W4c
(run 41784686434, 2026-11-04) stopped in the build on this row,
`st/f7/stm32f767zitx-pinctrl.dtsi: No such file or directory`, because the
runner's persistent 3.7 workspace predated W2 and never gained `hal_stm32`.
Issue 2249 (#3090) makes an existing west workspace follow the checkout's
manifest; the next nightly is the first to carry it. Renode itself provisioned
on the runner (`nros setup --tool renode: present 1.17.0`).

### W5 — Hardware runs

- **Status:** BLOCKED (deferred by the maintainer ruling of 2026-11-04: hardware work waits for W0's boards)

**DEFERRED (maintainer ruling 2026-11-04):** hardware work waits.

With W0's boards on the bench, flash each chapter's ELF with the chapter's
own flash line (`west flash`, the Pico's UF2 copy, the UNO R4's USB-DFU) and
run the chapter's run section against a host router. Record each in the
registry: `runs` gains `"hardware"`, `last_run` is the date, the log goes to
`docs/roadmap/data/`. The chapter's flash line loses the 2176 sentence in the
same commit the date lands.

- **Acceptance:** three dated hardware runs; the evidence page shows
  "Boots on hardware, manual, <date>" beside the emulator status; no flash
  line in those chapters still says "unverified".
- **Decision step:** a board whose twin passes and whose bench fails is an
  issue against the descriptor, and the chapter's flash section keeps the
  sentence; the twin track stays. A bench pass with a twin fail does not exist
  under RFC-0115 D4 (the board would not be in the book).

### W6 — The SDK index's `platform` field says what it means

- **Owner:** nros 241.
- **Status:** OPEN

User ruling, 2026-11-17 (issue 2539, question 3). `[board.fvp-aemv8r-smp]` in
`nros-sdk-index.toml` says `platform = "bare-metal"`, while the board is a
Zephyr board (`packages/boards/nros-board-zephyr/boards/fvp-aemv8r-smp/`).
Measured: the row installs only `arm-fvp`, the simulator, which no single OS
owns. So for that row the field means "what to install", not "which OS",
and the name misleads anyone who reads it as the board's platform.

- **Do:** rename the field, or split it into two, so its meaning is plain.
  Then update every reader of the index (`nros-pkg-index`, the Python readers
  in `scripts/lib/`, and the gates that read it).
- **Acceptance:** no `[board.*]` row's `platform` contradicts the board
  package it provisions, and a reader that meets the old key name refuses it
  with a message naming the new one.

## Issues homed here (2026-11-02)

| issue | work item | why it belongs here |
| --- | --- | --- |
| [#2659](../issues/archived/2659-qemu-ladder-falls-past-pin.md) | — | **Resolved** 2026-11-17: a missing pinned QEMU for a target the store builds is unmet in the harness and refused by the shell ladder, and `tier-preconditions` reports it. Homed 2026-11-16. The test harness's QEMU ladder falls to `$PATH` when the pinned QEMU is missing, so a test can pass on an emulator CI does not run: an old QEMU halted a locked-up guest and read green on host 118 while the pinned one failed it. |
| [#2164](../issues/archived/2164-zephyr-serial-join-main-priority-and-rx-ring-default.md) | W4c | Re-homed 2026-11-05 from phase-474 T3 (archived). Resolved 2026-11-21 on the S32K344 board, not a twin (no emulator paces the UART): joins into a live domain hold the 1024 RX-ring default (high water 766-767, no overflow), so the default stays. |
| [#2194](../issues/archived/2194-zephyr-board-knob-rung.md) | W3 | **Resolved** 2026-11-02. The Nucleo-F767ZI and Pico W descriptors now state their RAM knobs in `[knobs]`, and the Zephyr leaf road carries the board rung. Listed here because W3 is where it was found. |
| [#2202](../issues/2202-zenoh-defaults-sized-for-big-ram.md) | W3 | An undeclared zenoh C image falls back to pool and heap defaults sized for host-scale RAM (~400 KB on a 520 KiB part). Every small board this phase adds meets them, and 2194's board rung (resolved) is where a board overrides them. |
| [#2388](../issues/archived/2388-zephyr-cpp-leaf-census-tl-slots-two.md) | W3 | **Resolved** 2026-11-16: no longer reproduces; the C and C++ talkers and a standalone census-sized C++ leaf each link one slot on mps2. Found measuring 2202 (2026-11-10). The census-sized Zephyr C++ talker leaf keeps 2 transient-local retention slots, the undeclared default, where the C leaf and the C++ workspace image keep 1. |
| [#2185](../issues/archived/2185-zephyr-chapter-workspace-unpatched.md) | W4 (W3 for the descriptor) | **Resolved** 2026-11-07. The generic `zephyr` descriptor states `[board.provisioning] zephyr_line = "3.7"`, so `nros setup board zephyr --zephyr-workspace <ws>` works (it refused before, which also stopped `zephyr-west-app.md`'s Rust track). The Zephyr module refuses a Rust image whose workspace lacks the cargo-features patch, on every road. `patches/4.4.sh` carries that patch. `zephyr.md`, `zephyr-west-app.md` and the BYO template run the step after `west update`. |
| [#2230](../issues/archived/2230-wokwi-twin-has-no-runner.md) | W4b | **Wontfix** 2026-11-06 (ruling, RFC-0115 Amendment 1). Homed 2026-11-04 from archived phase-529. The Pico W's Wokwi twin had no runner package, so `nros run` refused it; Wokwi is no twin any more. |
| [#2283](../issues/archived/2283-wokwi-demoted-to-community.md) | W4b | **Resolved** 2026-11-06. Records the ruling and the cleanup: the Pico W is hardware-only and the Wokwi tooling left the tree. |
| [#2379](../issues/archived/2379-zephyr-qemu-boards-state-board-run-qemu.md) | W3 | **Resolved** 2026-11-16 (fixed by 1a7d61024a; its unrun a53 SMP cell now ACCEPTs). Homed 2026-11-09 (phase-544, where issue 2172's one-source rule landed, is closing). The Zephyr QEMU boards (`mps2-an385-zephyr`, `qemu-cortex-a53`) state `[board.run.qemu]` so the harness reads them from the descriptor, held to Zephyr's own `run_qemu` line before every boot; `nros run` keeps the `west` road. |
| [#2375](../issues/archived/2375-renode-chain-lifetime-unmeasured.md) | W4c | **Resolved** 2026-11-15. `killed_run_verb` has the Nucleo twin's SIGKILL and Ctrl-C cases, through the real `renode` runner. A negative control (the chain tie removed) turns the SIGKILL case red. |
| [#2607](../issues/archived/2607-zephyr-stale-workspace-module-fails-as-dtsi-error.md) | W2 | **Resolved** 2026-11-15. Found measuring 2375. A workspace missing a module `west.yml` lists (here `hal_stm32`, which W2 brought back) fails deep in configure as a devicetree "No such file", including when the module directory exists but the workspace's own manifest copy omits it. `just zephyr build-fixtures` now refuses it before configure when a board in the build needs the module, naming `just zephyr setup`, and `just zephyr doctor` reports it as `[MISSING]`. |
| [#2629](../issues/archived/2629-fvp-runner-model-parameter-rows.md) | W3 | **Resolved** 2026-11-16 (W3 addition above). Filed 2026-11-16 from the Autoware safety island (GH #4007). `fvp-aemv8r-smp`'s twin needs FVP model parameters (the SMSC NIC enable, tap networking, a UART output file) that no board or image row can state, so the consumer passes them through `ARMFVP_EXTRA_FLAGS` and parses `build.ninja` to boot the model. |
| [#2630](../issues/archived/2630-fvp-aemv8r-newlib-lacks-fabsl.md) | W3 | **Resolved** 2026-11-16. GitHub #4017, consumer ASI on `fvp-aemv8r-smp`. newlib declares no `fabsl` where long double is binary128, so Eigen's long-double `absdiff` stopped every C++ TU; `zephyr/cxx-compat/cmath` supplies `fabsl` and `copysignl` (exact sign-bit builtins) on newlib only, and ASI drops its BOARD-keyed define. |
| [#2631](../issues/archived/2631-s32z270-rtu0-zephyr-board-descriptor.md) | W3 | **Resolved** 2026-11-16. GitHub #4014, consumer ASI. The `s32z270-rtu0-zephyr` descriptor (`west_board = "s32z2xxdc2@D/s32z270/rtu0"`, link-only); a revision in `west_board` now drops out of the `BOARD_<X>` symbol and the per-board file stem, as Zephyr's own rule does. |
| [#2632](../issues/2632-s32z270-freertos-rtd-variant.md) | W3 | GitHub #4015, consumer ASI on S32Z270 hardware. The NXP RTD variant `s32z270-freertos-rtd` (GCC/ARM_CR52_GIC port, gated NXP kernel + RTD, nano-ros tasks on the port's `xTaskCreate*Fpu`) landed 2026-11-16; the NETC netif glue stays open (needs the RTD on a host). |
| [#2811](../issues/archived/2811-s32z270-rtu0-zephyr-builds-evidence.md) | W3 | **Resolved** 2026-11-21. The `s32z270-rtu0-zephyr` row reads Builds: the gate's `zephyr-module-fixtures` job links its C++ Cyclone image (fetching `hal_nxp` for that job only, RAM 4.85 MB of 7 MiB), and a Zephyr fixture's west board id now counts for the row whose descriptor names it. |
| [#2242](../issues/archived/2242-persistent-west-workspace-lacks-new-module.md) | W4c | Closed 2026-11-05 as a duplicate of [#2249](../issues/archived/2249-zephyr-workspace-manifest-never-refreshed.md), fixed by #3090: an existing workspace now follows the checkout's manifest. `just zephyr setup` had skipped `west update` on a present workspace, so the newly allowlisted `hal_stm32` never reached a persistent runner. |

## Out of scope

Hardware CI lanes, Arduino GIGA R1 WiFi, Nucleo-H743ZI, ESP32 revival, WiFi on
the Zephyr 3.7 line, Windows-native toolchains (phase-523 documents a container
or WSL road). The education lab series and the adoption probes are phase-523's
successor items and read this phase's tracks.

## Acceptance for the phase

- The book names only boards with a passing twin track.
- `nros setup <board>` installs the twin; no chapter asks the reader to install
  an emulator by hand.
- Every board fact (twin, hardware, cadence, last run, breadth, chapter
  anchors) is typed once, in the registry, and every table and track is
  generated from it.
- Each of the three purposes has a board it can buy, replay in the twin before
  the box arrives, and flash from the same chapter.

## RFC-0120 (2026-11-03): what changes for this phase

[RFC-0120](../design/0120-nros-configure-one-resolver.md) adds `nros configure`. It covers what `nros sync` did, plus census, resolve and generated files. Every road calls it, and `nros build`/`nros run` call it implicitly when stale, like cargo. `nros sync` becomes its alias. A leaf that states no entities is sized from its census, and a host C/C++ compiler is required. Every host configure takes one pass, including a plain `west build`. The work is [phase-530](phase-530-nros-configure-single-pass.md). For this phase:

- **W3, W4.** The plain `west build -b <board> <leaf> -- -DNROS_IMAGE=<id>` road these twins use stays supported. After phase-530 W4 it configures in one pass and is census-sized, the same as `nros build`. Twin builds need a host C/C++ compiler.
- **Issue 2315** ([#2315](../issues/archived/2315-run-router-auto-collides-running-router.md), `nros run --router auto` started a second router over the one a chapter started) is W4's. Resolved 2026-11-09: `--router auto` reuses a zenoh router already on the locator, decided by a zenoh `InitSyn`/`InitAck` exchange, and refuses any other holder.
- **Issue 2185** (the chapter's unpatched west workspace) is separate and stays W4's (resolved 2026-11-07). RFC-0120 makes the hook call `nros configure`, and does not apply the Zephyr patch set.
