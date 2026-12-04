---
id: 3104
title: "`nros build`'s Zephyr Rust preflight asks rustup's default toolchain, so it refuses a target that `nros setup board` installed on the pin the build uses"
status: resolved
resolved: 2026-12-04
resolved_in: "`check_zephyr_rust` asks rustup on `board_rust_channel`, the toolchain the cargo road's check asks"
type: bug
severity: medium
area: [cli, setup, zephyr, rust]
related: [issue-2288, issue-2370, issue-2546, issue-2151]
found: 2026-12-04
---

## What happens

Measured on host 175, 2026-12-04, on main `fba3c8854c`. A project scaffolded
outside the checkout:

```console
$ nros new server_scaf --template server --lang rust --rmw zenoh --board rpi-pico-w-zephyr
$ cd server_scaf && nros setup board rpi-pico-w-zephyr --zephyr-workspace ~/.nros/workspaces/zephyr/3.7
  (c) rust targets: rustup target add thumbv6m-none-eabi
info: component rust-std for target thumbv6m-none-eabi is up to date
...
nros setup board rpi-pico-w-zephyr: consumer Zephyr tree provisioned
$ nros build
Error: missing prerequisites for this build:
  - Rust target `thumbv6m-none-eabi` (a Rust image on board `rpi-pico-w-zephyr`)
      run: rustup target add thumbv6m-none-eabi
```

The host's rustup default is `stable` (1.98.1, no `thumbv6m-none-eabi`). The
pin is `1.99.0`, which has it. Setup answered for the pin, and the build
refused on the default. Running the remedy as printed adds the target to the
default, a toolchain this build never uses.

## Cause

`preflight::check_zephyr_rust` asks `rust_target_installed(&target, None,
root)` and `rust_component_installed(c, None, root)`: no toolchain, so rustup
answers for whatever the project directory resolves to, which for a scaffolded
project is the default.

But the Zephyr Rust lane does not build on the default there. Issue 2546 made
the Zephyr module pin a project that chose no toolchain
(`nros_pin_default_rust_toolchain()`, `RUSTUP_TOOLCHAIN=<pin>` on the lane).
Issue 2370 taught the cargo road's preflight the same rule,
`board_rust_channel(board, nano_ros_root, Some(root))`, which returns the pin
when rustup reports its "(default)" and nothing else chose a toolchain. The
Zephyr Rust check (issue 2151) predates both and was never moved onto it.

## Fix

`check_zephyr_rust` takes the SDK root and asks both rustup probes on
`board_rust_channel(...)`, the same toolchain the cargo road's check asks.
When that is a pin, the remedy names it (`rustup target add <t> --toolchain
<pin>`), so following the remedy installs where the build looks.

## Acceptance

- On a host whose default toolchain lacks the board's target and whose pin
  has it, a scaffolded Zephyr Rust project passes preflight and builds.
- On a host whose pin lacks it, the refusal's remedy names `--toolchain
  <pin>`.
- A project that chose its own toolchain (`rust-toolchain.toml`,
  `RUSTUP_TOOLCHAIN`) is still asked about that one.

## Resolved (2026-12-04)

Measured on host 175 against the same scaffolded `server` project, with
`thumbv6m-none-eabi` on the pin (`1.99.0`) and not on the default `stable`:

- CLI at main `fba3c8854c`: refused, exactly as above.
- CLI with this fix: no prerequisite refusal; the build reaches cargo. On
  main the compile then stops on issue 2962's portable-atomic conflict,
  which is a different defect with its own fix. With that fix, and the
  target added to the default by hand (so the old check passed), the same
  project links at 228,048 B RAM; the two fixes have not been run together.

Not measured here: the remedy text on a host whose pin lacks the target
(removing it from the shared pin would break other builds on this host).
It is the same `" --toolchain {c}"` spelling the cargo road's check has
printed since issue 2370.
