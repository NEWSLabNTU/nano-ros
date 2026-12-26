set working-directory := '..'

default:
    @just --list --justfile {{source_file()}}

# ChibiOS/RT (GitHub #7726): the Nucleo-H753ZI board and its Renode twin.
#
# ChibiOS is GPLv3. Its source is FETCHED into the store (`[source.chibios]`),
# never committed, and an image that links it is an internal test result that
# no CI step publishes (`just check chibios-images-never-published`). The
# platform runs in its own CI job (`chibios-twin` in nightly.yml), which builds
# and runs here and uploads nothing.

# What the ChibiOS board needs: the ChibiOS tree, the Arm toolchain, Renode.
[group("setup")]
setup:
    nros setup nucleo-h753zi-chibios

# Build the platform conformance image (fixture row `chibios-platform-conformance`).
[group("examples")]
build-conformance:
    bash scripts/build/workspace-fixtures-build.sh chibios rust --id chibios-platform-conformance

# Run the conformance image in the Renode twin: every check, in order.
[group("main")]
test-conformance: build-conformance
    #!/usr/bin/env bash
    set -e
    source scripts/build/cargo.sh
    cargo_nextest_args=($(nros_cargo_nextest_args))
    # Through gate-nextest.sh, the one runner that applies the flake quarantine.
    bash scripts/test/gate-nextest.sh chibios-twin "${cargo_nextest_args[@]}" \
        -p nros-tests --test chibios_twin_platform_conformance
