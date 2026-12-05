# Test failures

Failures in the repository's own test suites and checkout builds. The
user-facing troubleshooting page is the user book's
[Troubleshooting](../../guide/deploy/troubleshoot.html).

## Checkout: zenoh-pico submodule not found

**Symptom**:
```
zenoh-pico submodule not found at /path/to/zenoh-pico. Run: git submodule update --init
```

**Solution**: init that one submodule, scoped — **not** `--recursive`. The
transitive closure is large and mostly irrelevant to any one task, and the
launch toolchain's third-level runtime submodules are never built by nano-ros.

```bash
git submodule update --init packages/rmw/zenoh/zpico-sys/zenoh-pico
```

Better still, `nros setup <board> --rmw zenoh` (or
`nros setup --source zenoh-pico`) fetches it shallow.

## Checkout: zenoh-pico CMake defines do not take effect

After `cargo clean -p zpico-sys`, also `touch
packages/rmw/zenoh/zpico-sys/build.rs` so the build script reruns.

## Zephyr workspace patch

`just setup zephyr` applies the `Z_FEATURE_INTEREST` / `Z_FEATURE_MATCHING`
patch the user book's troubleshooting page describes to the in-tree Zephyr
workspace automatically.


## Tests Hang Forever

**Symptom**: Integration tests hang indefinitely.

**Possible causes**:
1. **No zenohd router running**: Many tests require a zenohd router
2. **Port already in use**: Another process is using port 7447
3. **Network misconfigured**: TAP or bridge interfaces not set up

**Solutions**:
```bash
# Check if zenohd is running
pgrep zenohd

# Check if port 7447 is in use
ss -tlnp | grep 7447

# Verify QEMU bare-metal TAP (only needed for QEMU bare-metal platforms)
ip addr show tap0
```

## Zephyr Tests Skip

**Symptom**: All Zephyr tests are skipped.

**Cause**: The test framework couldn't find the Zephyr workspace or required components.

**Solution**: Ensure the Zephyr workspace is properly configured:
```bash
# Default location: $repo/zephyr-workspace/ (gitignored, in-tree).
# Legacy setups: $repo/../nano-ros-workspace/ (auto-detected).
ls -la zephyr-workspace
nros doctor

# Or set explicitly
export NROS_ZEPHYR_WORKSPACE=/path/to/zephyr-workspace

# Verify west is available
west --version
```

## Gate: `store-pins: REFUSED` or `store-pins: WARNING`

**Symptom**: `just ci gate` or `just ci quick` stops before running any lane:

```
store-pins: REFUSED — 1 required tool(s) are in the store (/home/you/.nros/store) but not at this checkout's pin:
    xrce-agent       pin 1.2.0 absent (present: 1.1.0) -> nros setup --tool xrce-agent
```

or goes on after a warning:

```
store-pins: WARNING — 1 opt-in tool(s) are in the store (...) but not at this checkout's pin, so they are OFF PATH for this run:
    sccache          pin 0.9.0 absent (present: 0.8.0) -> nros setup --tool sccache
```

**Cause**: `activate.sh` puts a store tool on `PATH` only at the version this
checkout's `nros-sdk-index.toml` pins. The store has the tool, but at another
version, usually because a sibling checkout or an older checkout provisioned
it. A required tool missing from `PATH` would make the gate's verdict about a
different toolchain, so the gate refuses. An opt-in tool (sccache) only costs
speed: without it every compile is uncached.

**Solution**: run the command each line names, then re-run the gate:

```bash
nros setup --tool xrce-agent
```

`bash scripts/check/check-store-pins.sh --live` repeats the check alone.

## Gate: the `gate host share` line, and a gate on a busy host

**What it prints**: every gate's first lines say how much of the host it took:

```
gate host share: nproc 80, load1 22.9 at gate start -> NROS_GATE_TOKENS=57, NROS_GATE_JOBS=57 (free CPUs, floor 20; ...)
```

The gate sizes its build-token pool and its nextest job count from the CPUs
nothing else is using: `nproc` minus the 1-minute load, never below a floor of
a quarter of the CPUs (at least 4). It measures once, at gate start, and every
lane inherits the numbers.

**On a busy host** (load above half the CPUs) it adds a warning and the top
runnable work by user and command name:

```
gate host share: WARNING -- this host is already busy (load1 52.0 > 40, half of 80 CPUs). Long lanes may run past their timeout; a red here can be the host's. ...
```

Treat a red from such a run as no verdict until it reproduces on a quiet host:
long build lanes can run past their nextest timeout on CPU starvation alone.

**Knobs**:

- `NROS_GATE_TOKENS` / `NROS_GATE_JOBS`: set both to choose the size yourself;
  the measurement is then skipped.
- `NROS_GATE_MAX_LOAD=<n>`: refuse to start (exit 3, `gate host share:
  REFUSED`) when the 1-minute load is above `<n>`. Off by default.
