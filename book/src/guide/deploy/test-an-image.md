# Test an image

<!-- type: how-to · level: 2 -->

An image becomes a test once it states what its console must show. `nros test`
builds every such image that runs on this machine, runs it, and checks its
console, then says which tests failed.

## Make an image a test

Add an `[image.<id>.test]` table to the image in the bringup's `system.toml`:

```toml
[image.linux]
board = "linux"

[image.linux.test]
expect = ["Publishing:"]
timeout = 30
```

Its keys are `nros run`'s grading flags: `expect`, `expect_regex`, `forbid`,
`forbid_regex`, `settle` and `timeout`. One more, `exit`, is the exit code the
target must end with. [system.toml keys](../../reference/system-toml.md)
lists what each one means. The image stays an ordinary image: `nros build`,
`nros run` and `nros flash` treat it as before.

A test passes when every `expect` line has appeared within `timeout` seconds
(60 if the table states none) and no `forbid` line has. With `exit` and no
expectation, it passes when the target ends with that code. Only a host
process or an emulator reports one; a board does not, so a board's test needs
an expectation.

## Run the tests

Run `nros test` in the project. It prints one line per test, then a summary:

```text
PASS  tw_node_bringup:linux            host                2.9 s

1 test(s): 1 passed, 0 failed
```

The build output and the router's messages go to stderr. Each run keeps its
logs in a directory of its own, `build/nros/test/run-<time>-<pid>/<image>/`:
the console in `console.log`, and the router's in `router.log`. A later run
never overwrites them. `-v` streams the console as well. A failing test's line
says why it failed. The summary then shows the last lines of its console and
the log's path:

```text
FAIL  talker_node_bringup:linux        host               12.2 s  timed out after 8.0 s without `This line is never printed`

1 test(s): 0 passed, 1 failed

FAIL talker_node_bringup:linux: timed out after 8.0 s without `This line is never printed`
  | [INFO] talker_node: [9716162.814898] Publishing: 'Hello World: 7'
  | nros: termination signal received; closing the RMW session
  log: …/build/nros/test/run-1796045627-3802429/talker_node_bringup_linux/console.log
```

`nros test` exits 0 when every test passed and 1 when any failed. A selection
with no test image in it is an error, never a pass. `--json` prints the
results as one JSON document, for CI.

## Choose which tests run

| Command | Runs |
| --- | --- |
| `nros test` | Every test image whose board runs on this machine: the host, or an emulator such as QEMU |
| `nros test <image>…` | Only those images |
| `nros test --board <board>` | The test images built for that board, real hardware included |
| `nros test --all` | Every test image, real hardware included |

A board that needs real hardware is flashed and its console watched, as
`nros flash --monitor` does. When a debug probe programs it (`pyocd`,
`jlink`, `openocd`, `probe-rs`, …), the console opens before the flash, so
the boot lines are in the log, and `timeout` counts from the end of the
flash. Any other flasher, such as a serial bootloader, flashes first and
says that boot lines may be missing. It is tested only when you name it or pass
`--all`, so a plain `nros test` never fails over a board nobody asked for. A
named board that is not attached fails its tests and is never skipped. The
failure names the board, and `nros bench scan` records which port a board is
on.

Tests run one after another, since two can need the same port, router or
emulator network.

## Each test gets a router of its own

A test never joins a zenoh router it did not start. For each test, `nros test`
starts one on a free loopback port and stops it when the test ends:

- A host process is told the router's address in `NROS_LOCATOR`.
- An emulator still dials the address its image was built with. QEMU's user
  network forwards that address to the test's own router.

So your own `zenohd` can keep running on `7447` during a test run, and two
`nros test` runs on one host do not see each other's topics.

Some links cannot be isolated this way: an XRCE agent or a serial link, a
real board, an emulator with no user network to forward, or an image that
also reaches the host for something other than its router. Such a test uses
the router at the image's locator, as `nros run` does, and its line and the
summary say so:

```text
PASS  xrce_talker_bringup:linux        host                3.4 s
      NOT isolated: the image's link is an XRCE agent's, and `own` starts a zenoh router only
```

A test that is NOT isolated can pass on a line another process caused. Stop
your own router before you run it.

`nros run --router own` asks for the same router by hand. Where `nros test`
falls back and says NOT isolated, `nros run` refuses instead and names the
reason.

## Check what reached the build

Two checks read a configured CMake or west build dir once it is built,
before anything runs:

```console
nros image check <id> --knobs
nros image check <id> --priority-plan
```

- `--knobs` holds every knob the build resolved to the value the compiler was
  handed. A value can be resolved right and still not arrive, for example when
  a second consumer reads the raw setting. Each knob that did not arrive is
  printed as `  - NAME=...`.
- `--priority-plan` holds a Zephyr image to the priority plan its entry
  codegen recorded in `nros_priority_plan.json`: the bands resolved again from
  the image's `zephyr/.config`, every derived task in the application band,
  and the priorities the generated entry runs.

Both exit 0 when the check passes, 1 when it fails and 2 when it cannot run,
for example on a cargo-built image, which leaves no configured build dir. For
a build that `nros build` did not drive, such as a project that runs
`west build` itself, name the directory: `nros image check --knobs --build-dir build`.
