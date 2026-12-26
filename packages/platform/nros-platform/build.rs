// Copyright (c) 2026, NEWSLab NTU.
// SPDX-License-Identifier: Apache-2.0

//! Resolve `NROS_MEMORY_HEAP_BYTES` for `src/zephyr_heap.rs`, and refuse a
//! `clock.source` this crate's port cannot resolve.
//!
//! The arena size used to be read straight from the environment with
//! `option_env!`. That has two defects this build script exists to fix, and
//! `check-kconfig-knob-forwarding` fails the build without it.
//!
//! 1. A bare environment read does not reach the Zephyr Rust lane. Kconfig
//!    knobs live in `$DOTCONFIG`, and `nros_zephyr_build::Knob` is the one
//!    spelling that resolves BOTH (issue 0460) -- environment first, then
//!    `CONFIG_*`, then the platform/board rung, then the default.
//!
//! 2. `option_env!` is baked at compile time and, with no build script, cargo
//!    never invalidates on a change to it: an already-built rlib is reused
//!    with the previous size compiled in, and the image starves exactly as if
//!    the knob had never been set. Reading the variable here emits the
//!    `rerun-if-env-changed` that makes a change take effect.
//!
//! The default stays 64 KiB, matching the zenoh images' previous
//! `CONFIG_HEAP_MEM_POOL_SIZE=65536`, so a converted image is RAM-neutral
//! before tuning.

const DEFAULT_HEAP_SIZE: usize = 64 * 1024;

fn main() {
    // Hand this crate's resolved features to its direct dependents as `links`
    // metadata (`DEP_<LINKS>_FEATURES`). `nros`'s build script passes them on
    // to the size probe, which has to build this crate with the features the
    // linked build unified, not only those its consumer named.
    {
        let mut features: Vec<String> = std::env::vars()
            .filter(|(_, v)| v == "1")
            .filter_map(|(k, _)| {
                k.strip_prefix("CARGO_FEATURE_")
                    .map(str::to_ascii_lowercase)
            })
            .collect();
        features.sort();
        println!("cargo:features={}", features.join(","));
    }

    // phase-400 W6 — this knob does NOT get the `[knobs.memory]` platform and
    // board rungs, and the reason is structural rather than a decision.
    //
    // `nros-board-common` owns the ladder and depends on THIS crate, so a
    // build-dependency the other way is a cycle — cargo rejects it outright.
    // That is the difference from `nros-node`, which board-common does not
    // depend on and which therefore could take it.
    //
    // Nothing is lost in practice: on Zephyr the rung those tables would
    // provide is already served by Kconfig, which `Knob` reads from
    // `$DOTCONFIG` (issue 0460). The platform states the value where a Zephyr
    // image already looks for it.
    //
    // phase-400 W6 — and it NOW HAS the toml rungs. This comment used to end
    // "giving it the toml rungs would need the ladder types in a crate BELOW
    // both — a real refactor, not a dependency line", and that refactor
    // happened: `nros-platform-config` is exactly that crate, extracted so the
    // reader could reach crates `nros-board-common` cannot.
    //
    // The `memory` tenant already mapped this knob — `("zephyr", "heap_bytes")
    // => "NROS_MEMORY_HEAP_BYTES"` — so the ladder modelled it while the only
    // reader could not consult it.
    //
    // issue 1504 / phase-468 W4 — this used to read
    // `from_build_env().map(memory_value).unwrap_or_else(|| knob_usize(..))`,
    // and the comment above it claimed `memory_value` composed "env, then
    // Kconfig via `$DOTCONFIG`, then the platform/board rung". It does not:
    // `memory()` has NO Kconfig rung and never had one. So on every build that
    // exports `NROS_PLATFORM_NAME` — which is every build the nros road drives
    // — the ~~`knob_usize`~~ arm was unreachable and `CONFIG_NROS_MEMORY_HEAP_BYTES`
    // reached the C lane and not this one. Issue 0460, in the knob that sizes
    // the Zephyr heap.
    //
    // The two are not alternatives, they are RUNGS, so they compose: `Knob` is
    // the ladder (env, then `$DOTCONFIG`), `memory_rungs()` supplies the
    // platform/board rung below it, and `DEFAULT_HEAP_SIZE` is the builtin.
    let rung = nros_platform_config::platform_config::BuildRungs::from_build_env()
        .and_then(|r| r.memory_rungs().heap_bytes);
    let size = nros_zephyr_build::knob("NROS_MEMORY_HEAP_BYTES")
        .rung(rung)
        .resolve(DEFAULT_HEAP_SIZE);

    // phase-593 W1 (RFC-0034 D9) -- on a rest-of-RAM image the arena is the
    // RAM the link left free, and the arena's own size is 0. The C lane's
    // configure decides that and hands cargo `NROS_MEMORY_HEAP_BYTES=0`
    // (`nros_cargo_build.cmake`; the floor lives on the C side). The Rust lane
    // inherits no cmake environment (issue 0460), so with no value in the
    // environment it reads the same Kconfig bool here. A size in the
    // environment is a stated one, so a fixed arena.
    let env_stated = nros_zephyr_build::knob("NROS_MEMORY_HEAP_BYTES")
        .stated_env()
        .is_some();
    let size = if !env_stated
        && nros_zephyr_build::kconfig_enabled("CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM")
    {
        0
    } else {
        size
    };

    // `zephyr_heap.rs` keeps its `option_env!` read; this simply makes the
    // value it sees the RESOLVED one rather than whatever happened to be in
    // the ambient environment.
    println!("cargo:rustc-env=NROS_MEMORY_HEAP_BYTES={size}");
    println!("cargo:rerun-if-env-changed=NROS_MEMORY_HEAP_BYTES");

    refuse_unsupported_clock_source();
}

/// RFC-0141 D1 — the wall-clock sources a port can resolve, refused at build
/// time when the image names one its port cannot. Every image compiles this
/// crate with exactly one `platform-*` feature on, on every road (cargo,
/// cmake, west), so this is the one place that knows both the port and the
/// image's `clock.source`. Without it a POSIX image naming `sntp` would build
/// and silently read `CLOCK_REALTIME`.
fn refuse_unsupported_clock_source() {
    // Zephyr calibrates (SNTP, the zenoh HLC); every other port answers from
    // its own clock or has none. `board` (the board's wall-clock hook,
    // RFC-0141 D2) is resolved on the posix and freertos ports so far, where
    // the C port resolves the selection at its first wall-clock read.
    let ports: &[(&str, &str, &[&str])] = &[
        (
            "PLATFORM_ZEPHYR",
            "zephyr",
            &["platform", "sntp", "zenoh-hlc"],
        ),
        ("PLATFORM_POSIX", "posix", &["platform", "board"]),
        ("PLATFORM_FREERTOS", "freertos", &["platform", "board"]),
        ("PLATFORM_THREADX", "threadx", &["platform"]),
        ("PLATFORM_NUTTX", "nuttx", &["platform"]),
        ("PLATFORM_MPS2_AN385", "mps2-an385", &["platform"]),
        ("PLATFORM_STM32F4", "stm32f4", &["platform"]),
    ];
    let Some((_, port, supported)) = ports
        .iter()
        .find(|(feature, _, _)| std::env::var_os(format!("CARGO_FEATURE_{feature}")).is_some())
    else {
        return; // no port selected (a host test, `platform-cffi` alone)
    };
    let Some(value) = nros_zephyr_build::knob("NROS_CLOCK_SOURCE").stated_choice() else {
        return; // the default, `platform`, which every port has
    };
    let refused: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|s| !supported.contains(s))
        .collect();
    if !refused.is_empty() {
        let why = if refused.contains(&"board") {
            " (`board` is resolved on the posix and freertos ports only so far)"
        } else {
            ""
        };
        panic!(
            "nros-platform: `[knobs.clock] source = \"{value}\"` names {}, which the {port} \
             port cannot resolve{why}. The {port} port resolves: {}.",
            refused.join(", "),
            supported.join(", ")
        );
    }
    // RFC-0141 D2: the build names the knob that asks for the board hook, so
    // a link error about `nros_board_wall_clock_ns` reads as the image's
    // choice rather than a missing nano-ros symbol.
    if value.split(',').any(|s| s.trim() == "board") {
        println!(
            "cargo:warning=nros-platform: `[knobs.clock] source = \"{value}\"` names `board`: \
             the image's board must define `bool nros_board_wall_clock_ns(uint64_t *)`; \
             nano-ros compiles no default, so a missing one fails the link"
        );
    }
}
