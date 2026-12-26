//! Build script for nros-log.
//!
//! Resolves the logging tenant (`[knobs.log]`, RFC-0086 / RFC-0049) and writes
//! it to `$OUT_DIR/nros_log_config.rs`:
//!
//! | knob                        | builtin | what it sizes or gates                          |
//! | --------------------------- | ------- | ----------------------------------------------- |
//! | `NROS_LOG_DYNAMIC_LOGGERS`  | 16      | runtime-logger arenas (phase-479 W5)            |
//! | `NROS_LOG_MAX_LEVEL`        | `trace` | the compile-time severity CEILING (issue 1037)  |
//! | `NROS_LOG_BUFFER_BYTES`      | 256     | the per-call formatting buffer (issue 1037)     |
//! | `NROS_LOG_EARLY_RECORDS`    | 4       | records held for delivery (issues 1037, 2000)   |
//! | `NROS_LOG_ROSOUT_RECORDS`   | 16      | the `/rosout` queue depth (issue 1037)          |
//! | `NROS_LOG_FORMAT`           | `text`  | finished text, or compact frames (see below)   |
//!
//! and derives one `cfg`, `nros_log_clock`, from the platform's `clock`
//! CAPABILITY (below).
//!
//! # The ladder (RFC-0049), highest rung first
//!
//! 1. the environment variable — which is also how an image's
//!    `[image.<id>] env` reaches this script on the cargo road (the generated
//!    `nros-cargo.toml`'s `[env]`) and the cmake road (`corrosion_set_env_vars`);
//! 2. `CONFIG_<knob>` in the `.config` named by `$DOTCONFIG` (the west road,
//!    issue 0460);
//! 3. the platform/board rung, `[knobs.log] <name>` in an `nros-board.toml`
//!    or an `nros-platform.toml`, reached through `NROS_BOARD_TOML` /
//!    `NROS_PLATFORM_NAME`;
//! 4. the builtin.
//!
//! The values are COUNTS (and one level name), so `rerun-if-env-changed` on
//! them is right; the board descriptor is a PATH and is watched by content
//! inside `BuildRungs` (issue 0491).
//!
//! # The retired cargo features
//!
//! Each knob replaced a pick-one feature family (`dynamic-loggers-<N>`,
//! `max-level-*`, `buffer-size-<N>`, `early-records-<N>`, `rosout-records-<N>`).
//! They could not express "the image overrides the board": cargo UNIONS
//! features with no precedence, so two crates picking different members
//! silently got whichever the old `const fn` tested first, and three of the
//! families spelled "off" as a feature, which RFC-0086 D5 forbids (issue 1037).
//! They were deprecated for one release (honoured with a warning) and are
//! RETIRED since phase-555 W3: the names stay declared in `Cargo.toml` only so
//! that selecting one reaches this script, which stops the build naming the
//! knob and the value to state. A name that cargo no longer knew would fail as
//! "unknown feature" with no word about the knob, and the RFC-0103 rule for
//! retired names is the same: keep the refusal, never drop the row.
//!
//! # The compact format
//!
//! `NROS_LOG_FORMAT=compact` sends each record as an index into the ELF's
//! `.nros_log` section plus its raw arguments, and the host formats it. Two
//! things cannot work then, and each stops the build naming the way back
//! (`format = "text"`): the `rosout` feature, which publishes finished text
//! (an image that states the format in its own knob table is built without the
//! stock one, so this is an image that names `rosout` or takes the format from
//! the environment or its board), and a platform or board that does not declare
//! `[capabilities] compact_log_section = true`, the promise that its linker
//! script keeps the section out of flash and places the GNU build-id note the
//! records name their ELF by. A compact build sets `cfg(nros_log_compact)`,
//! which switches the log macros to the call site in `nros-log-macros`.
//!
//! # The clock is a capability, not a knob (issue 1037)
//!
//! `Record::timestamp_ns` and the `nros_*_throttle!` family need the platform's
//! `nros_platform_clock_ns`. `nros_log_clock` is set when EITHER
//!
//! * the lane resolved a platform (or board) declaring `[capabilities] clock =
//!   true` — every in-tree port does — or
//! * the `platform-clock` feature is on. That one survives, because it only
//!   PULLS CODE IN (a link-time requirement), which D5 allows: `nros-c`'s
//!   `platform-*` arms set it, since a linked port is exactly when the symbol
//!   exists, and so does a road that names no platform to this script.
//!
//! A bare `cargo test -p nros-log` has neither, so its test binaries never
//! reference the symbol and link without a port. A platform that declares
//! `clock = false` while the feature is on is refused: one of the two is wrong,
//! and records stamped `0` would be the silent answer.
//!
//! # C and C++
//!
//! Every knob here reaches the C and C++ surfaces through this crate, which
//! `nros-c` / `nros-cpp` link: the ceiling through [`Logger::is_enabled`]
//! (which `rclc_log_emit_at` and `rclc_logger_is_enabled` call), the arenas and
//! rings because they ARE this crate's. The one thing that does not follow is
//! the C printf front-ends' own stack frame (`NROS_LOG_FMT_BUFFER_SIZE` in
//! `<rclc/log.h>`, 256): it is compiled in the CALLER's translation unit from a
//! header that has no per-build value to read. A C record is therefore bounded
//! by `min(255, NROS_LOG_BUFFER_BYTES)` — the Rust side clips it where it is
//! stored or rendered.
//!
//! [`Logger::is_enabled`]: https://docs.rs/nros-log

use std::{env, fmt::Write as _, path::Path};

use nros_platform_config::platform_config::{BuildRungs, LOG_LEVELS, parse_log_level};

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

    let out_dir = env::var("OUT_DIR").unwrap();

    // `None` when no lane names a platform (a bare `cargo build` or `cargo
    // test`), and then every rung is simply absent.
    let build = BuildRungs::from_build_env();
    let rungs = build.as_ref().map(|r| r.log_rungs()).unwrap_or_default();

    // Each read is spelled LITERALLY, not through a table: the knob gates and
    // the census harvest a read from its call site (`check-knob-single-reader`).
    let dynamic_loggers = family(
        &DYNAMIC_LOGGERS,
        nros_zephyr_build::knob("NROS_LOG_DYNAMIC_LOGGERS")
            .rung(rungs.dynamic_loggers)
            .stated(),
    );
    let buffer_size = family(
        &BUFFER_SIZE,
        nros_zephyr_build::knob("NROS_LOG_BUFFER_BYTES")
            .rung(rungs.buffer_bytes)
            .strict_env()
            .stated(),
    );
    let early_records = family(
        &EARLY_RECORDS,
        nros_zephyr_build::knob("NROS_LOG_EARLY_RECORDS")
            .rung(rungs.early_records)
            .strict_env()
            .stated(),
    );
    let rosout_records = family(
        &ROSOUT_RECORDS,
        nros_zephyr_build::knob("NROS_LOG_ROSOUT_RECORDS")
            .rung(rungs.rosout_records)
            .strict_env()
            .stated(),
    );
    // A level NAME as well as a number, so it is read as text. `stated_str`
    // emits no env watch (it also serves a PATH-valued caller); this value is a
    // word, so watching it as text is right.
    println!("cargo:rerun-if-env-changed=NROS_LOG_MAX_LEVEL");
    let max_level_stated = nros_zephyr_build::knob("NROS_LOG_MAX_LEVEL")
        .stated_str()
        .map(|raw| {
            parse_log_level(&raw).unwrap_or_else(|| {
                panic!(
                    "\n\nnros-log: NROS_LOG_MAX_LEVEL='{raw}' is not a level. Expected one of \
                     {} (or 0..={}).\n",
                    LOG_LEVELS.join(", "),
                    LOG_LEVELS.len() - 1
                )
            })
        })
        .or(rungs.max_level);
    let max_level = family(&MAX_LEVEL, max_level_stated);

    println!("cargo:rerun-if-env-changed=NROS_LOG_FORMAT");
    let compact = match nros_zephyr_build::knob("NROS_LOG_FORMAT")
        .stated_choice()
        .as_deref()
    {
        None | Some("text") => false,
        Some("compact") => true,
        // `stated_choice` refuses anything outside the registry's members.
        Some(other) => unreachable!("log.format = {other}"),
    };
    if compact {
        if let Some(why) = compact_refusal(
            env::var_os("CARGO_FEATURE_ROSOUT").is_some(),
            build.as_ref().map(|r| r.platform.as_str()),
            build.as_ref().and_then(|r| r.capability(COMPACT_SECTION)),
        ) {
            panic!("\n\nnros-log: {why}\n");
        }
    }

    // nros-c and nros-cpp read this as `DEP_NROS_LOG_COMPACT`, so their
    // C/C++ call sites take the format this crate resolved, never a second
    // reading of the knob.
    println!("cargo::metadata=compact={}", u8::from(compact));
    println!("cargo::rustc-check-cfg=cfg(nros_log_compact)");
    if compact {
        println!("cargo::rustc-cfg=nros_log_compact");
    }

    let clock = clock(build.as_ref());
    println!("cargo::rustc-check-cfg=cfg(nros_log_clock)");
    if clock {
        println!("cargo::rustc-cfg=nros_log_clock");
    }
    let task_identity = task_identity(build.as_ref());
    println!("cargo::rustc-check-cfg=cfg(nros_log_task_identity)");
    if task_identity {
        println!("cargo::rustc-cfg=nros_log_task_identity");
    }

    let mut contents = String::new();
    // phase-479 W5, issue 1037.
    let _ = write!(
        contents,
        "// Written by `build.rs`. See its module docs.\n\
         /// `NROS_LOG_DYNAMIC_LOGGERS`: loggers `get_or_create_logger` may create (0 = lookup only).\n\
         pub(crate) const DYNAMIC_LOGGER_CAPACITY: usize = {dynamic_loggers};\n\
         /// `NROS_LOG_MAX_LEVEL`: the compile-time ceiling, as an index into \
         trace..fatal, off ({name}).\n\
         pub(crate) const MAX_LEVEL: u8 = {max_level};\n\
         /// `NROS_LOG_BUFFER_BYTES`: bytes of the per-call formatting buffer.\n\
         pub(crate) const BUFFER_SIZE: usize = {buffer_size};\n\
         /// `NROS_LOG_EARLY_RECORDS`: records held for delivery (0 = none).\n\
         pub(crate) const EARLY_RECORDS: usize = {early_records};\n\
         /// `NROS_LOG_ROSOUT_RECORDS`: the `/rosout` queue depth.\n\
         #[cfg_attr(not(feature = \"rosout\"), allow(dead_code))]\n\
         pub(crate) const ROSOUT_RECORDS: usize = {rosout_records};\n\
         /// `NROS_LOG_FORMAT`: `true` when records leave the board compact.\n\
         pub(crate) const COMPACT: bool = {compact};\n",
        name = LOG_LEVELS[max_level],
    );
    std::fs::write(Path::new(&out_dir).join("nros_log_config.rs"), contents).unwrap();
}

/// The capability a platform or board declares when its linker script places
/// the `.nros_log` section `(INFO)`: kept in the ELF, loaded nowhere.
const COMPACT_SECTION: &str = "compact_log_section";

// RFC-0145 D3/D7, ruled 2026-11-29.
/// Why a `log.format = compact` image cannot be built, or `None`.
///
/// `rosout` publishes finished text, which a compact image never has on the
/// board. A road whose linker script does not place the string section would
/// load every format string into flash, which is the cost compact exists to
/// remove, so it stops instead of building something that only looks smaller.
fn compact_refusal(rosout: bool, platform: Option<&str>, placed: Option<bool>) -> Option<String> {
    if rosout {
        return Some(
            "/rosout needs finished log text, and this image logs in the compact format \
             (NROS_LOG_FORMAT=compact). An image that states `log.format = \"compact\"` \
             in its own `[image.<id>.knobs.log]` already builds without the stock /rosout, \
             so this one either names `rosout` (in its `features` or its \
             `node_interfaces` list) or takes the format from elsewhere (the \
             environment or its board). If it names `rosout`, stop naming it. If the \
             format comes from elsewhere, set `format = \"compact\"` in the image's own \
             `[image.<id>.knobs.log]`, which drops the stock /rosout for you. Or log in \
             the text format (`format = \"text\"`)."
                .to_string(),
        );
    }
    if placed == Some(true) {
        return None;
    }
    let road = platform.map_or_else(
        || "this build names no platform".to_string(),
        |p| format!("platform `{p}` does not declare `[capabilities] {COMPACT_SECTION} = true`"),
    );
    Some(format!(
        "NROS_LOG_FORMAT=compact needs a linker script that keeps the `.nros_log` \
         section in the ELF without loading it, and {road}. Set \
         `[knobs.log] format = \"text\"`, or build for a board whose linker script \
         places it."
    ))
}

/// One knob and the retired feature family it replaced (every family here
/// came with phase-479 W5).
struct Family {
    /// The env front-end; the Kconfig symbol is `CONFIG_<knob>`.
    knob: &'static str,
    /// The `[knobs.log]` key (board or platform descriptor).
    toml_key: &'static str,
    builtin: usize,
    /// Legal values, inclusive. Out of range is a build error naming the knob.
    range: (usize, usize),
    /// The retired features, by the value each one named.
    features: &'static [(usize, &'static str)],
}

const DYNAMIC_LOGGERS: Family = Family {
    knob: "NROS_LOG_DYNAMIC_LOGGERS",
    toml_key: "dynamic_loggers",
    builtin: 16,
    range: (0, 1024),
    features: &[
        (0, "dynamic-loggers-0"),
        (8, "dynamic-loggers-8"),
        (32, "dynamic-loggers-32"),
    ],
};

/// Below 128 a C++ runtime refusal (`RUNTIME_REFUSAL_MAX` = 160 with its
/// prefix, `log.hpp`) stops fitting; the old family's floor was 128 too.
const BUFFER_SIZE: Family = Family {
    knob: "NROS_LOG_BUFFER_BYTES",
    toml_key: "buffer_bytes",
    builtin: 256,
    range: (128, 4096),
    features: &[
        (128, "buffer-size-128"),
        (256, "buffer-size-256"),
        (512, "buffer-size-512"),
        (1024, "buffer-size-1024"),
    ],
};

const EARLY_RECORDS: Family = Family {
    knob: "NROS_LOG_EARLY_RECORDS",
    toml_key: "early_records",
    builtin: 4,
    range: (0, 256),
    features: &[
        (0, "early-records-0"),
        (8, "early-records-8"),
        (16, "early-records-16"),
    ],
};

/// A depth of 0 would be a `KEEP_LAST(0)` `/rosout` publisher, which is not a
/// QoS; an image that wants no `/rosout` leaves the `rosout` feature off.
const ROSOUT_RECORDS: Family = Family {
    knob: "NROS_LOG_ROSOUT_RECORDS",
    toml_key: "rosout_records",
    builtin: 16,
    range: (1, 1024),
    features: &[
        (8, "rosout-records-8"),
        (32, "rosout-records-32"),
        (64, "rosout-records-64"),
    ],
};

/// Indices into [`LOG_LEVELS`]; `fatal` (5) had no feature.
const MAX_LEVEL: Family = Family {
    knob: "NROS_LOG_MAX_LEVEL",
    toml_key: "max_level",
    builtin: 0,
    range: (0, 6),
    features: &[
        (0, "max-level-trace"),
        (1, "max-level-debug"),
        (2, "max-level-info"),
        (3, "max-level-warn"),
        (4, "max-level-error"),
        (6, "max-level-off"),
    ],
};

/// Resolve one family: the stated knob or the builtin, after refusing any
/// retired feature of the family.
fn family(f: &Family, stated: Option<usize>) -> usize {
    let selected: Vec<(usize, &str)> = f
        .features
        .iter()
        .copied()
        .filter(|(_, feat)| {
            let var = format!("CARGO_FEATURE_{}", feat.to_uppercase().replace('-', "_"));
            env::var_os(var).is_some()
        })
        .collect();
    if let Some(e) = refusal(f, &selected) {
        panic!("\n\nnros-log: {e}\n");
    }
    let value = stated.unwrap_or(f.builtin);
    let (lo, hi) = f.range;
    if !(lo..=hi).contains(&value) {
        panic!(
            "\n\nnros-log: {} = {value} is outside {lo}..={hi}.\n",
            f.knob
        );
    }
    value
}

/// Why the build must stop, when a retired feature of `f` is selected: the
/// features by name, and the knob and value each one meant.
fn refusal(f: &Family, selected: &[(usize, &str)]) -> Option<String> {
    let Family { knob, toml_key, .. } = f;
    if selected.is_empty() {
        return None;
    }
    // `max_level` is carried as an index; say it by name.
    let show = |v: usize| {
        if *knob == MAX_LEVEL.knob {
            LOG_LEVELS
                .get(v)
                .map_or_else(|| v.to_string(), |l| (*l).to_string())
        } else {
            v.to_string()
        }
    };
    let asks = selected
        .iter()
        .map(|(n, feat)| format!("`{feat}` (= {knob}={})", show(*n)))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "the cargo feature(s) {asks} are retired. State the value once as {knob}=<v> \
         instead: `[image.<id>.knobs.log] {toml_key}`, the board's `[knobs.log] {toml_key}`, \
         CONFIG_{knob} on Zephyr, or the environment. Then drop the feature."
    ))
}

/// Whether `nros_platform_clock_ns` is linked: the platform's `clock` FACT,
/// or the `platform-clock` feature that pulls a port in. See the module docs.
/// Issue 2762 -- whether the linked port answers `nros_platform_current_task_id`,
/// decided as [`clock`] is: the `platform-task-identity` feature or the
/// platform's `[capabilities] task_identity` fact, and the two may not
/// contradict.
fn task_identity(build: Option<&BuildRungs>) -> bool {
    let feature = env::var_os("CARGO_FEATURE_PLATFORM_TASK_IDENTITY").is_some();
    let fact = build.and_then(|r| r.capability("task_identity"));
    match (feature, fact) {
        (true, Some(false)) => panic!(
            "\n\nnros-log: the `platform-task-identity` feature is on, and platform `{}` \
             declares `[capabilities] task_identity = false`. One of them is wrong: the feature \
             promises `nros_platform_current_task_id` at link time and the descriptor says the \
             port has none.\n",
            build.map(|r| r.platform.as_str()).unwrap_or("?")
        ),
        (true, _) | (false, Some(true)) => true,
        (false, _) => false,
    }
}

fn clock(build: Option<&BuildRungs>) -> bool {
    let feature = env::var_os("CARGO_FEATURE_PLATFORM_CLOCK").is_some();
    let fact = build.and_then(|r| r.capability("clock"));
    match (feature, fact) {
        (true, Some(false)) => panic!(
            "\n\nnros-log: the `platform-clock` feature is on, and platform `{}` declares \
             `[capabilities] clock = false`. One of them is wrong: the feature promises \
             `nros_platform_clock_ns` at link time and the descriptor says the port has none.\n",
            build.map(|r| r.platform.as_str()).unwrap_or("?")
        ),
        (true, _) | (false, Some(true)) => true,
        (false, _) => false,
    }
}
