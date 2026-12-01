//! Build script for `nros-rmw-xrce-cffi`.
//!
//! Compiles the K.2.0–K.2.4 C backend (`packages/rmw/xrce/nros-rmw-xrce/src/*.c`)
//! plus the vendored micro-XRCE-DDS-Client + micro-CDR sources directly
//! into a single static archive, then exposes the
//! `nros_rmw_xrce_register` symbol to the Rust side via `extern "C"`.
//!
//! Issue 1068 — this script OWNS NO SOURCE LIST. The set of C files compiled
//! here is read from `packages/rmw/xrce/xrce-sources.txt`, and
//! `nros-rmw-xrce/CMakeLists.txt` (the C/C++ consumers' entry point) reads the
//! same file. There used to be two hand-copied lists held together by a
//! comment; they drifted, and the drift was silent — `NROS_LINK_IP=0` dropped
//! `udp_transport{,_posix}.c` on this side and not on the CMake side, so a
//! serial-only XRCE node could not be built from C or C++ and the symptom was
//! a bigger image rather than an error. Adding a source file to only one lane
//! is now impossible: neither lane names one.
//!
//! phase-321 W1.d — the old comment named `packages/rmw/xrce/xrce-sys/build.rs`
//! as the mirror; that crate is deleted and only the DIRECTORY survives,
//! because it hosts the micro-XRCE-DDS-Client and micro-CDR submodules both
//! lanes compile from.

use std::{env, fs, path::PathBuf};

// Issue 1896 — the private `nros_` prefix on the vendored client's symbols.
#[path = "build_symbol_prefix.rs"]
mod symbol_prefix;

// NROS-XRCE-COMPILED-TREES-BEGIN
/// The `xrce-sources.txt` trees THIS lane compiles — phase-420 W9 step 4.
///
/// All three, and that is the point: the archive this script produces is the
/// one both lanes link, so it has to hold every TU. `nros-rmw-xrce/CMakeLists.txt`
/// declares the complementary set (`_xrce_compiled_trees`, `backend` only) and
/// LINKS this archive for the vendored halves instead of compiling them a second
/// time. Gate: `just check xrce-one-vendored-compile`.
///
/// Load-bearing, not a comment: the row loop asserts membership, so dropping a
/// tree here fails the build rather than silently shrinking the archive.
///
/// Why the split cannot go the other way — measured, phase-420 W9 step 4: the
/// backend TU `platform_aliases.c` DEFINES `uxr_millis`/`uxr_nanos`, which the
/// vendored `uxr` TUs call, while the backend TUs call the vendored session API.
/// The two halves are mutually recursive at link time, so they cannot be two
/// archives without `--start-group`, which rustc does not emit. One archive, or
/// a link that resolves by luck of ordering.
const COMPILED_TREES: &[&str] = &["uxr", "ucdr", "backend"];
// NROS-XRCE-COMPILED-TREES-END

/// The name of the pointer file this script writes into `OUT_DIR`.
///
/// `nros-rmw-xrce/CMakeLists.txt` links the archive cc-rs produces here, and
/// the archive's NAME and the generated headers' LOCATION are facts of this
/// script — so this script states them, in the one place a consumer can find
/// them from `OUT_DIR` alone. `just check rmw-xrce` locates `OUT_DIR` itself,
/// out of `cargo build --message-format=json`'s `build-script-executed`
/// message; it is NOT globbed, because `<hash>` is not predictable and taking
/// the first match of a glob is issue 0500's defect.
///
/// NOT `cargo::metadata=` — measured 2026-09-05: with no `links` key that
/// channel's `env` array comes back EMPTY in the JSON, and a `links` key buys
/// nothing here because the consumer is a CMake project, which can read no
/// `DEP_<LINKS>_*` at all.
const VENDOR_BUILD_POINTER: &str = "nros-xrce-vendor-build.txt";

// phase-420 W9 — this script OWNS NO CONFIGURATION VALUE either. The MTU
// defaults that used to live here as ~~`XRCE_TRANSPORT_MTU_DEFAULT`~~ /
// ~~`XRCE_SERIAL_MTU_DEFAULT`~~, every other `@TOKEN@` the two upstream
// `config.h.in` templates take, every `#cmakedefine` toggle, and every knob's
// minimum are read from `packages/rmw/xrce/xrce-config.txt`, which
// `nros-rmw-xrce/CMakeLists.txt` reads too. Same remedy as the source list one
// file over (issue 1068): the values were restated in both lanes, and the
// lanes had already stopped agreeing.

/// RFC-0125 D2 (phase-563 W2) — matched-only wire publish is not available
/// on XRCE: the agent owns matching, so the client cannot tell whether a
/// remote subscriber is matched. An image that asks for it is refused here,
/// on every road, rather than built with the knob silently ignored.
fn refuse_matched_only_wire() {
    let stated = nros_zephyr_build::knob("NROS_RMW_MATCHED_ONLY_WIRE").stated();
    if stated.is_some_and(|v| v != 0) {
        panic!(
            "NROS_RMW_MATCHED_ONLY_WIRE=1 (`[image.<id>.knobs.rmw] matched_only_wire`) is not \
             available on XRCE-DDS: the agent decides which subscribers are matched, so this \
             image cannot tell when the wire is needed. Remove the setting, or build the image \
             on zenoh."
        );
    }
}

fn main() {
    // RFC-0071 D9 — announce this backend to dependents (see `links`).
    println!("cargo:nros_rmw_backend=xrce");
    // phase-454 W6.b — the derivation's negative controls, on the NORMAL path.
    // A control nobody runs decays into a comment (`check-gate-selftests`
    // holds the same line for the Python gates), and this one guards a rule
    // whose failure is silent in the expensive direction: an image whose pool
    // grew because half the formula came from a declaration and half from a
    // literal still builds, boots and passes every knob gate.
    xrce_demand_selftest();
    println!("cargo:rerun-if-changed=build_symbol_prefix.rs");
    refuse_matched_only_wire();

    // issue 1558 — this counted FOUR parents because phase-321 W2.d moved the
    // crate one level deeper (`packages/xrce/` -> `packages/rmw/xrce/`), and
    // with the old three every vendored path came out doubled
    // (`<repo>/packages/packages/rmw/xrce/...`). The comment left at the time
    // states the reason for a rule better than a count can: *a `.parent()`
    // chain is a relative path that no grep for "../" can find — only a build
    // does*. The marker walk has no count to get wrong.
    let workspace = nros_build_paths::repo_root();
    let xrce_sys = workspace.join("packages/rmw/xrce/xrce-sys");
    let xrce_c = workspace.join("packages/rmw/xrce/nros-rmw-xrce");
    let microcdr = vendored(&xrce_sys, "micro-cdr");
    let microxrce = vendored(&xrce_sys, "micro-xrce-dds-client");

    // Phase 145.4 — source-list drift / submodule-presence gate (mirrors the
    // zpico-sys 136.6 gate). The vendored uxr / micro-cdr C sources come from
    // git submodules; a missing checkout or an upstream bump that renamed a
    // source dir would otherwise surface as a confusing cc-rs "file not found"
    // mid-compile. Verify each vendored root resolves to a directory with .c
    // files (or subdirs) up front, with a clear init hint, and emit
    // rerun-if-changed so a submodule bump retriggers the build.
    for (label, root, hint) in [
        (
            "micro-xrce-dds-client",
            microxrce.join("src/c"),
            // #0390 — lead with the `nros setup` vocabulary a CLI-provisioned
            // user has; the label IS the `[source.*]` name. git line kept as the
            // underlying mechanism.
            "nros setup --source micro-xrce-dds-client  \
             (or: git submodule update --init packages/rmw/xrce/xrce-sys/micro-xrce-dds-client)",
        ),
        (
            "micro-cdr",
            microcdr.join("src/c"),
            "nros setup --source micro-cdr  \
             (or: git submodule update --init packages/rmw/xrce/xrce-sys/micro-cdr)",
        ),
        (
            "nros-rmw-xrce",
            xrce_c.join("src"),
            "in-repo wrapper — expected at packages/rmw/xrce/nros-rmw-xrce/src",
        ),
    ] {
        let has_sources = std::fs::read_dir(&root)
            .map(|entries| {
                entries.flatten().any(|e| {
                    e.path().extension().is_some_and(|x| x == "c")
                        || e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if !root.is_dir() || !has_sources {
            panic!(
                "nros-rmw-xrce-cffi: vendored `{label}` source root {} is missing or has no \
                 .c files — submodule not initialised or upstream layout drifted. Fix: {hint}",
                root.display()
            );
        }
        println!("cargo:rerun-if-changed={}", root.display());
    }

    // Issue 1069 — the two generated config headers take their version from
    // these files (`vendored_project_version`), so a submodule bump that moves
    // only the `project(… VERSION …)` line must still re-run this script. The
    // loop above watches `src/c`, which a version-only bump need not touch.
    for cml in [
        microxrce.join("CMakeLists.txt"),
        microcdr.join("CMakeLists.txt"),
    ] {
        println!("cargo:rerun-if-changed={}", cml.display());
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // Phase 129.C.1 — platform fanout driven by `target_os` alone.
    // `nros-rmw-xrce-cffi` is platform-blind after 129.NET.3: the
    // session UDP path runs `xrce_nros_udp_init` on top of
    // `nros_platform_udp_*` regardless of platform. The build script
    // only still cares about `target_os` for two narrow reasons:
    //   1. Whether to compile the upstream `udp_transport*.c` and
    //      `util/time.c` POSIX-only TUs (they call libc directly).
    //   2. Whether to define `_POSIX_C_SOURCE` (needed to unlock
    //      `clock_gettime` / `getaddrinfo` in POSIX libc headers).
    // No `CARGO_FEATURE_PLATFORM_*` reads — the features that used
    // to gate these were deleted in 129.C.1.
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let host_is_posix = matches!(
        target_os.as_str(),
        "linux" | "macos" | "freebsd" | "netbsd" | "openbsd"
    );
    // 129.C.1 — ~~`transport_zephyr_udp`~~ was superseded by `transport_nros_udp`,
    // so upstream's Zephyr platform is off everywhere. That used to be a
    // `let feat_zephyr = false;` here feeding a dead `else if` branch in the
    // header generator; phase-420 W9 moved it to `flag uxr
    // UCLIENT_PLATFORM_ZEPHYR never` in the shared manifest, where the CMake
    // lane makes the same claim from the same line.
    let is_posix = host_is_posix;
    let is_embedded = !host_is_posix;
    // Phase 204.7 — `NROS_LINK_IP=0` drops the IP (UDP/TCP) transport on a
    // serial-only hosted node (mirrors the zenoh `Z_FEATURE_LINK_*` gate). It gates
    // both the upstream `udp_transport*.c` sources and the `UCLIENT_PROFILE_UDP/TCP`
    // defines below. Embedded XRCE already excludes IP (custom transport), so this
    // only matters on POSIX. Default (unset) → IP on, unchanged.
    println!("cargo:rerun-if-env-changed=NROS_LINK_IP");
    let ip = !matches!(
        env::var("NROS_LINK_IP").ok().as_deref(),
        Some("0") | Some("false") | Some("off")
    );

    // Issue 1068 — the source list is DERIVED, not mirrored. Both this build
    // script and `nros-rmw-xrce/CMakeLists.txt` read
    // `packages/rmw/xrce/xrce-sources.txt`; neither holds a source path of its
    // own. See that file's header for the format and for why the conditions
    // live there rather than here.
    let manifest_path = workspace.join("packages/rmw/xrce/xrce-sources.txt");
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    let manifest = SourceManifest::read(&manifest_path);

    // phase-420 W9 — the same treatment for the VALUES. One statement of every
    // template token, every profile toggle and every knob, read by both lanes.
    let config_path = workspace.join("packages/rmw/xrce/xrce-config.txt");
    println!("cargo:rerun-if-changed={}", config_path.display());
    let config = ConfigManifest::read(&config_path);
    let knobs = KnobResolver::new();

    // NROS-XRCE-CONDITIONS-BEGIN — the boolean this lane supplies for each
    // condition token. `check-xrce-source-manifest` asserts the CMake lane
    // answers exactly this token set, and that it is exactly the set the two
    // manifests use; a manifest, not this match, decides what a token covers.
    //
    // ONE vocabulary for both manifests on purpose: `xrce-sources.txt` selects
    // FILES with these tokens and `xrce-config.txt` selects PROFILE DEFINES
    // with them, and those two answers have to agree — a header promising
    // `UCLIENT_PROFILE_UDP` whose `udp_transport.c` was not compiled is the
    // 1068 failure wearing a link error.
    let condition = |token: &str| -> bool {
        match token {
            "always" => true,
            // `util/time.c` calls `clock_gettime` / `nanosleep`;
            // `transport_posix_{udp,serial}.c` need <sys/socket.h> /
            // <termios.h>. Embedded targets supply their own time and
            // transport through the registry.
            "posix" => is_posix,
            // Phase 204.7 — `NROS_LINK_IP=0` sheds the IP link on a
            // serial-only node. Embedded XRCE already excludes IP.
            "posix_ip" => is_posix && ip,
            // Issue 2579 — the backend's own UDP transport needs no libc, only
            // the `nros_platform_udp_*` ABI, so it follows the knob alone; a
            // serial-only image compiles a stand-in that references no
            // network symbol.
            "ip" => ip,
            "no_ip" => !ip,
            // phase-420 W9 — a toggle compiled off on every target. Stated
            // rather than omitted: an omitted `#cmakedefine` is `/* #undef */`
            // under `configure_file` and an UNTOUCHED `#cmakedefine` line
            // under a hand substitution, so silence is two different headers.
            "never" => false,
            other => panic!(
                "nros-rmw-xrce-cffi: an xrce manifest uses condition token `{other}`, which \
                 this build script does not answer. Add an arm here AND in \
                 nros-rmw-xrce/CMakeLists.txt — a token only one lane answers \
                 builds the two lanes differently.",
            ),
        }
    };
    // NROS-XRCE-CONDITIONS-END

    // Generate config headers.
    generate_config(
        &out_dir,
        &microcdr.join("include/ucdr/config.h.in"),
        "include/ucdr/config.h",
        "ucdr",
        vendored_project_version(&microcdr.join("CMakeLists.txt"), "microcdr"),
        &config,
        &config_path,
        &knobs,
        &condition,
    );
    generate_config(
        &out_dir,
        &microxrce.join("include/uxr/client/config.h.in"),
        "include/uxr/client/config.h",
        "uxr",
        vendored_project_version(&microxrce.join("CMakeLists.txt"), "microxrcedds_client"),
        &config,
        &config_path,
        &knobs,
        &condition,
    );

    let mut build = cc::Build::new();
    // issue 0383 — implicit-function-declaration / int-conversion as errors
    // (`warnings(false)` only omits `-Wall`/`-Wextra`; cc-rs passes no `-w`).
    nros_cc_flags::strict_decls(&mut build);
    build
        .std("c99")
        .warnings(false)
        // Phase 204.9 — size: `-Os` + per-fn/data sections so the embedded
        // link path's `--gc-sections` (204.8) can strip unused XRCE surface.
        .opt_level_str("s")
        .flag_if_supported("-ffunction-sections")
        .flag_if_supported("-fdata-sections")
        .define("_DEFAULT_SOURCE", None)
        .include(out_dir.join("include"))
        .include(microcdr.join("include"))
        .include(microxrce.join("include"))
        .include(microxrce.join("src/c"))
        .include(xrce_c.join("src"))
        .include(xrce_c.join("include"))
        .include(workspace.join("packages/core/nros-rmw-abi/include"))
        // RFC-0140 D11 (phase-581 W15) — <nros/env.h>, through which the C
        // sources read the environment (`nros-env`, linked after this archive
        // through `nros-rmw-cffi`).
        .include(workspace.join("packages/core/nros-env/include"))
        .include(workspace.join("packages/platform/nros-platform-api/include"));
    if is_posix {
        // `_POSIX_C_SOURCE` is what unlocks `clock_gettime`,
        // `getaddrinfo`, etc in `<sys/socket.h>` + `<time.h>` on
        // glibc / musl / macOS. Bare-metal & Zephyr stdlibs don't
        // ship these — gating the define keeps the embedded build
        // from pulling in headers it can't satisfy.
        build.define("_POSIX_C_SOURCE", Some("200809L"));
    }

    let tree_root = |tree: &str| -> PathBuf {
        match tree {
            "uxr" => microxrce.join("src/c"),
            "ucdr" => microcdr.join("src/c"),
            "backend" => xrce_c.join("src"),
            other => panic!(
                "nros-rmw-xrce-cffi: {} names unknown source tree `{other}`",
                manifest_path.display()
            ),
        }
    };

    // Collected rather than added straight to `build`: the symbol-prefix probe
    // below compiles the VENDORED ones first, with the final flags (issue 1896).
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut vendored_sources: Vec<PathBuf> = Vec::new();
    for row in &manifest.rows {
        // phase-420 W9 step 4.
        assert!(
            COMPILED_TREES.contains(&row.tree.as_str()),
            "nros-rmw-xrce-cffi: {} has a row in tree `{}`, which COMPILED_TREES does not \
             list. This lane compiles EVERY tree — the archive it produces is the one \
             `nros-rmw-xrce/CMakeLists.txt` links, so a tree missing here is a tree missing \
             from that link.",
            manifest_path.display(),
            row.tree,
        );
        if condition(manifest.condition_of(&row.group, &manifest_path)) {
            let src = tree_root(&row.tree).join(&row.path);
            if row.tree != "backend" {
                vendored_sources.push(src.clone());
            }
            sources.push(src);
        }
    }
    assert!(
        !sources.is_empty(),
        "nros-rmw-xrce-cffi: {} selected no sources — manifest or condition drift",
        manifest_path.display()
    );

    if is_embedded {
        // Tell `<uxr/client/config_internal.h>` not to require the
        // POSIX TUs we've just dropped from the source list.
        build.define("UCLIENT_PLATFORM_NO_POSIX", None);
    }

    // phase-420 W9 — the backend's `-D` pool knobs, from the shared manifest's
    // `define` records. Phase 207.6 is why they exist: a pub-only bare-metal
    // node drops subscribers/services to 1, the ring to 1 and the buffer to
    // 256, and with `STREAM_HISTORY=4` plus a 512-byte MTU the session struct
    // falls from ~390 KB to ~10–20 KB.
    //
    // A `define` row states NO default — `nros-rmw-xrce/src/internal.h` holds
    // it in an `#ifndef`, and that is the one statement of it. Nothing stated
    // ⇒ nothing defined ⇒ the header's default stands, identically in both
    // lanes.
    //
    // phase-454 W6.b — rung 3.5 sits between them: what the image's own
    // declarations imply, read from the sizing descriptor (RFC-0100 D4/D5). A
    // stated value still wins, and an image with no descriptor reaches exactly
    // the bytes it did before this wave.
    // Issue 1722 — whether a person already priced the parameter family's
    // request. A statement clears the refusal below; the define loop then
    // compiles the STATED number (rung 1/2 beats rung 3.5).
    let param_inbox_stated = knobs.stated(ENV_PARAM_REQUEST, 1, &config_path).is_some();
    let desc = sizing_descriptor();
    let mut demand = XrceDemand::derive_stated(desc.as_ref(), param_inbox_stated);
    // Issue 1743 — the service-server slots, completed from the runtime's own
    // servers. Both completing facts are the descriptor's since phase-486
    // (`[image] infra_families` and `model_nodes`; their `NROS_DECLARED_*`
    // carriers retired), passed in those carriers' spellings so the shared
    // rule keeps its one parser.
    // phase-556 W13 -- the tag may name `rosout` too; that family claims a
    // publisher and no service server, so it reaches XRCE through the
    // descriptor's publisher count, never through this term.
    let infra_families = desc.as_ref().and_then(|d| {
        d.image
            .infra_families()
            .stated()
            .map(|f| f.tag().to_string())
    });
    let model_nodes = desc
        .as_ref()
        .and_then(|d| d.image.model_nodes().stated().map(usize::to_string));
    // Issue 2553 -- the managed-node count the lifecycle family is priced
    // over, one state machine (five servers) each.
    let lifecycle_nodes = desc
        .as_ref()
        .and_then(|d| d.image.lifecycle_nodes().stated().map(usize::to_string));
    demand.derive_service_servers(
        desc.as_ref(),
        infra_families.as_deref(),
        model_nodes.as_deref(),
        lifecycle_nodes.as_deref(),
        host_is_posix,
    );
    if knobs.stated(ENV_SERVICE_SERVERS, 0, &config_path).is_some() {
        demand.keep_stated_server_total();
    }
    demand.report();
    for row in &config.defines {
        let value = knobs
            .stated(&row.env, row.min, &config_path)
            .or_else(|| demand.for_knob(&row.env));
        if let Some(n) = value {
            build.define(&row.macro_name, n.to_string().as_str());
        }
    }

    // Issue 1896 — every global the vendored client / micro-CDR define is
    // compiled as `nros_<name>`, so an image can hold a second, unrelated
    // Micro-XRCE-DDS-Client (PX4's `uxrce_dds_client`). See
    // `build_symbol_prefix.rs`. Applied last, so the probe compiles with the
    // exact flags the real objects get.
    let (prefix_header, renamed) = symbol_prefix::generate(&build, &vendored_sources, &out_dir);
    symbol_prefix::force_include(&mut build, &prefix_header);
    for src in &sources {
        build.file(src);
    }

    let archive_stem = "nros_rmw_xrce_c_inline";
    nros_cc_flags::header_deps::track_header_deps(&mut build);
    let archive_dir = nros_cc_flags::compile_commands::compile(&mut build, archive_stem);

    // phase-420 W9 step 4 — SAY WHERE THE ARCHIVE IS, in the one place a
    // consumer reaching `OUT_DIR` can read it.
    //
    // `nros-rmw-xrce/CMakeLists.txt` used to compile the vendored
    // micro-XRCE-DDS-Client and micro-CDR TUs a SECOND time, from the same
    // manifest with its own flags, so its CTest harness validated objects no
    // image contains. It now links THIS archive. Two facts have to cross that
    // seam — what cc-rs called the archive, and where `generate_config` put the
    // headers those objects were compiled against — and both are facts of this
    // file, so this file states them rather than the consumer guessing.
    //
    // A `#`-commented `key=value` file, the same dependency-free shape as
    // `xrce-sources.txt` / `xrce-config.txt`, so the reader needs no parser.
    let archive = archive_dir.join(format!("lib{archive_stem}.a"));
    assert!(
        archive.is_file(),
        "nros-rmw-xrce-cffi: cc-rs did not leave `{}` where this script expects it. \
         `nros-rmw-xrce/CMakeLists.txt` links that path.",
        archive.display()
    );
    if !renamed.is_empty() {
        symbol_prefix::verify(&archive, &renamed);
    }
    let pointer = out_dir.join(VENDOR_BUILD_POINTER);
    fs::write(
        &pointer,
        // phase-420 W9 step 4.
        format!(
            "# Written by nros-rmw-xrce-cffi/build.rs.\n\
             # Read by nros-rmw-xrce/CMakeLists.txt, which LINKS this archive instead of\n\
             # compiling the vendored micro-XRCE-DDS-Client / micro-CDR sources again.\n\
             # Do not hand-edit: it is regenerated on every build of this crate.\n\
             archive={}\n\
             include={}\n\
             prefix_header={}\n",
            archive.display(),
            out_dir.join("include").display(),
            prefix_header.display(),
        ),
    )
    .unwrap_or_else(|e| {
        panic!(
            "nros-rmw-xrce-cffi: cannot write {} ({e})",
            pointer.display()
        )
    });

    // Phase 129.NET.3 — `transport_nros_udp.c` references the
    // canonical `nros_platform_udp_*` ABI. Ship the sibling
    // `nros-platform-posix` C port inside this crate's static
    // archive whenever the build resolves to a POSIX host
    // (explicit `platform-posix` feature or host-OS auto-detect).
    // Consumers that bring their own platform-provider library
    // (e.g. the C SDK linked under cmake with `nano_ros_link_platform`)
    // must opt out by NOT selecting `posix` / `platform-posix`
    // and forcing a non-host target — otherwise the link hits
    // duplicate-symbol errors.
    if is_posix {
        let posix_src = workspace.join("packages/platform/nros-platform-posix/src");
        let mut posix_build = cc::Build::new();
        // issue 0383 — implicit-function-declaration / int-conversion as errors.
        nros_cc_flags::strict_decls(&mut posix_build);
        posix_build
            .std("c11")
            .warnings(false)
            .define("_DEFAULT_SOURCE", None)
            .define("_POSIX_C_SOURCE", Some("200809L"))
            .include(workspace.join("packages/platform/nros-platform-api/include"))
            .file(posix_src.join("platform.c"))
            .file(posix_src.join("net.c"))
            .file(posix_src.join("timer.c"))
            // issue 1776 — the termination guard is its own archive member.
            .file(posix_src.join("termination.c"));
        // RFC-0141 D2 (phase-582 W1d) — the SAME `[knobs.clock]` defines and
        // selection-named TU `nros-platform-cffi`'s `posix-c-port` copy gets,
        // from the same helper. The two copies are demand-driven duplicates
        // (issue 1779): whichever archive the linker scans first supplies
        // `platform.o`, so different defines would make the wall clock depend
        // on link order.
        if let Some(sel) = nros_zephyr_build::clock_selection::clock_selection() {
            for (name, value) in sel.c_defines() {
                posix_build.define(name, value.as_str());
            }
            if sel.board() {
                let board_tu = nros_zephyr_build::clock_selection::board_tu(
                    &workspace.join("packages/platform/nros-platform-api/include"),
                );
                println!("cargo:rerun-if-changed={}", board_tu.display());
                posix_build.file(board_tu);
            }
        }
        nros_cc_flags::header_deps::track_header_deps(&mut posix_build);
        // platform-port-provider-exempt: the SAME `nros-platform-posix` sources nros-platform-cffi's `posix-c-port` compiles, in a demand-driven (not whole-archive) archive — identical symbol sets, so a second member is never pulled (issue 1779: only a whole-archive or different port collides)
        nros_cc_flags::compile_commands::compile(&mut posix_build, "nros_platform_posix_link");
        println!("cargo:rerun-if-changed={}", posix_src.display());
    }
    // issue 1580 — declare every file the compiles above OPENED (the `-MMD`
    // depfiles): the vendored client + micro-CDR sources and headers, the
    // transport and platform ports, and the platform-api headers. The
    // directory watches below stay for the source LISTS this script reads.
    nros_cc_flags::header_deps::emit_header_deps(&out_dir);

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", xrce_c.join("src").display());
    println!(
        "cargo:rerun-if-changed={}",
        xrce_c.join("include").display()
    );
}

// NROS-XRCE-VERSIONS-BEGIN
/// The vendored tree's OWN statement of its version — issue 1069.
///
/// `MICROCDR_VERSION_STR` compiled as `"2.0.2"` here and `"2.4.1"` under the
/// CMake lane, for one tree that is 2.0.2: the versions were hand-restated in
/// four places (both lanes, plus two `nros-sdk-index.toml` rows) and disagreed.
/// Correcting the literals would have left the same four literals, so both
/// lanes read the fact instead — each vendored `CMakeLists.txt` says
/// `project(<name> VERSION "X.Y.Z")`, which is upstream telling us what the
/// tree is. `nros-rmw-xrce/CMakeLists.txt` has the CMake twin,
/// `_nros_xrce_project_version()`. Gate: `just check xrce-vendored-versions`.
///
/// NOT `git describe --tags`, which issue 1069 proposed: a submodule is fetched
/// by SHA with no tags, so `git -C …/micro-xrce-dds-client describe --tags`
/// answers "No tags can describe" on an ordinary checkout.
///
/// Panics rather than defaulting: a wrong version compiles into a public macro
/// and past upstream's own `#if UXR_CLIENT_VERSION_MAJOR >= 4` tripwire, so
/// "close enough" is exactly the failure mode being retired.
/// A vendored XRCE tree — RFC-0103 D5 / phase-484 W3c: `[source.<name>]`
/// through the one ladder (a local edit in the checkout submodule, the store
/// copy at the pin, the checkout), falling back to the checkout directory under
/// `xrce_sys` so the presence check below names the remedy. The NAME is both
/// the `[source.*]` row and the checkout directory, which is what
/// `check-xrce-vendored-versions` holds every hop to.
fn vendored(xrce_sys: &std::path::Path, name: &str) -> PathBuf {
    nros_build_paths::locate::try_source(name).unwrap_or_else(|_| xrce_sys.join(name))
}

fn vendored_project_version(cmakelists: &std::path::Path, project: &str) -> [String; 3] {
    let text = fs::read_to_string(cmakelists).unwrap_or_else(|e| {
        panic!(
            "nros-rmw-xrce-cffi: cannot read {} ({e}) — the vendored {project} checkout \
             is missing. Run `nros setup --source micro-cdr --source \
             micro-xrce-dds-client` (or `git submodule update --init`).",
            cmakelists.display()
        )
    });
    let mut found: Vec<[String; 3]> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("project(") else {
            continue;
        };
        let mut tok = rest.split_whitespace();
        if tok.next() != Some(project) {
            continue;
        }
        if !tok
            .next()
            .is_some_and(|k| k.eq_ignore_ascii_case("VERSION"))
        {
            continue;
        }
        let raw = tok.next().unwrap_or("").trim_matches('"');
        let parts: Vec<&str> = raw.split('.').collect();
        if parts.len() != 3
            || !parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            panic!(
                "nros-rmw-xrce-cffi: `project({project} VERSION …)` in {} does not state \
                 an X.Y.Z version (got `{raw}`).",
                cmakelists.display()
            );
        }
        found.push([
            parts[0].to_string(),
            parts[1].to_string(),
            parts[2].to_string(),
        ]);
    }
    match found.len() {
        1 => found.pop().unwrap(),
        n => panic!(
            "nros-rmw-xrce-cffi: expected exactly one `project({project} VERSION …)` line in \
             {}, found {n}. Upstream changed how it states its version — update BOTH lanes \
             (this function and `_nros_xrce_project_version()` in \
             nros-rmw-xrce/CMakeLists.txt) together.",
            cmakelists.display()
        ),
    }
}
// NROS-XRCE-VERSIONS-END

/// Fill in one upstream `config.h.in` from the shared manifest — phase-420 W9.
///
/// ONE implementation for both templates, and the CMake lane's `configure_file`
/// calls are the twin. Before this there were four: a hand-written
/// ~~`generate_ucdr_config`~~ and ~~`generate_uxr_config`~~ here, and two
/// `configure_file`s there, each restating the token values. The two lanes
/// already disagreed about the version (issue 1069) for exactly that reason.
///
/// `@PROJECT_VERSION*@` is the one thing NOT read from the manifest: it comes
/// from the vendored tree's own `project(<name> VERSION …)` line, because a
/// version stated in our manifest would be one more hand-written restatement
/// of a fact upstream already holds.
#[allow(clippy::too_many_arguments)]
fn generate_config(
    out_dir: &std::path::Path,
    template_path: &std::path::Path,
    out_rel: &str,
    template: &str,
    version: [String; 3],
    config: &ConfigManifest,
    config_path: &std::path::Path,
    knobs: &KnobResolver,
    condition: &dyn Fn(&str) -> bool,
) {
    let text = fs::read_to_string(template_path).unwrap_or_else(|e| {
        panic!(
            "nros-rmw-xrce-cffi: cannot read the upstream template {} ({e}) — the vendored \
             checkout is missing. Run `nros setup --source micro-cdr --source \
             micro-xrce-dds-client` (or `git submodule update --init`).",
            template_path.display()
        )
    });
    println!("cargo:rerun-if-changed={}", template_path.display());

    let [maj, min, pat] = version;
    let mut h = text
        .replace("@PROJECT_VERSION_MAJOR@", &maj)
        .replace("@PROJECT_VERSION_MINOR@", &min)
        .replace("@PROJECT_VERSION_PATCH@", &pat)
        .replace("@PROJECT_VERSION@", &format!("{maj}.{min}.{pat}"));

    // `value` — a fixed substitution.
    for row in config.values_for(template) {
        h = h.replace(&format!("@{}@", row.token), &row.literal);
    }

    // `knob` — a substitution someone may choose. The ladder and the minimum
    // both live in the manifest, so the CMake lane enforces the same floor on
    // the same input.
    for row in config.knobs_for(template) {
        let v = knobs.value(&row.env, row.default, row.min, config_path);
        h = h.replace(&format!("@{}@", row.token), &v.to_string());
    }

    // `flag` — a `#cmakedefine` toggle. CMake writes `#define NAME` when the
    // variable is truthy and `/* #undef NAME */` when it is not; match that
    // byte for byte, because these two headers are diffed as an acceptance
    // criterion and a stylistic difference would read as a real one.
    //
    // Match the whole LINE (`\n` boundary) so the `UCLIENT_PLATFORM_POSIX`
    // rule does not also fire on `UCLIENT_PLATFORM_POSIX_NOPOLL`.
    for row in config.flags_for(template) {
        let on = condition(&row.condition);
        let line = if on {
            format!("#define {}\n", row.token)
        } else {
            format!("/* #undef {} */\n", row.token)
        };
        h = h.replace(&format!("#cmakedefine {}\n", row.token), &line);
    }

    let out = out_dir.join(out_rel);
    fs::create_dir_all(out.parent().expect("config.h has a parent dir")).unwrap();
    fs::write(&out, h).unwrap();
}

/// The knob ladder — ONE implementation, shared by the template `knob` rows and
/// the backend `define` rows. phase-420 W9.
///
/// Rungs, highest first:
///
///   1. the environment variable    — a person, right now
///   2. `CONFIG_<env>` in `$DOTCONFIG` — a person, in the tree (Kconfig)
///   3. the `[knobs.xrce]` rung     — this lane only; see below
///   4. the manifest's `<default>`  — nobody stated one ([`Self::value`] only)
///
/// issue 0460 — rung 2 is why this is not a bare `env::var`. Every one of these
/// knobs is forwarded by `_nros_resolve_knob()` in
/// `zephyr/cmake/nros_cargo_build.cmake` with `set(ENV{...})`, which reaches
/// the C lane's re-baked command and NOT the Rust lane's: zephyr-lang-rust's
/// `rust_cargo_application` builds its own cargo invocation and inherits
/// nothing, so a Zephyr Rust image read every one of them as unset whatever
/// Kconfig said. The env name is the Kconfig name minus `CONFIG_`, so
/// `nros_zephyr_build::kconfig_key_for` DERIVES the pair rather than this file
/// tabulating it; `check-kconfig-knob-forwarding` proves the cmake list and the
/// one pairing table agree.
///
/// Rung 3 is the one asymmetry between the lanes, and it is stated in
/// `xrce-config.txt` rather than left for a reader to discover: reading a
/// `[knobs.xrce]` TOML needs a parser the CMake lane does not have, it covers
/// exactly two knobs, and it can only be delivered by a cargo build — so it
/// cannot fire in a lane with no cargo.
struct KnobResolver {
    rungs: nros_platform_config::platform_config::XrceKnobs,
}

impl KnobResolver {
    fn new() -> Self {
        // phase-400 W6 — the `[knobs.xrce]` rungs sit under the env front-end
        // and above the manifest defaults.
        Self {
            rungs: nros_platform_config::platform_config::BuildRungs::from_build_env()
                .map(|r| r.xrce_rungs())
                .unwrap_or_default(),
        }
    }

    fn rung(&self, env_name: &str) -> Option<usize> {
        match env_name {
            "NROS_XRCE_CUSTOM_TRANSPORT_MTU" => self.rungs.custom_transport_mtu,
            "NROS_XRCE_STREAM_HISTORY" => self.rungs.stream_history,
            _ => None,
        }
    }

    /// Rungs 1–3: what a person or a platform config STATED, or `None`.
    ///
    /// An environment value that is not a number PANICS — someone typed it in
    /// this shell and falling through to a default would answer a question they
    /// did not ask. A Kconfig value that is not a `usize` is ABSENT instead:
    /// `-1` is the documented DERIVE sentinel (phase-403 W8), and a knob left
    /// on it means "nothing stated", not "malformed".
    fn stated(&self, env_name: &str, min: usize, config_path: &std::path::Path) -> Option<usize> {
        // phase-468 W4 — the three rungs are `nros_zephyr_build::Knob`'s, the
        // tree's one knob ladder. `strict_env` is what keeps THIS reader's
        // refusal of a non-numeric environment value: it is an input to the
        // ladder rather than a second copy of it.
        let stated = nros_zephyr_build::knob(env_name)
            .strict_env()
            .rung(self.rung(env_name))
            .stated();
        if let Some(n) = stated {
            if n < min {
                panic!(
                    "nros-rmw-xrce-cffi: {env_name}={n} is below the minimum {min} stated in {}",
                    config_path.display()
                );
            }
        }
        stated
    }

    /// Rungs 1–4: the value to compile with.
    fn value(
        &self,
        env_name: &str,
        default: usize,
        min: usize,
        config_path: &std::path::Path,
    ) -> usize {
        self.stated(env_name, min, config_path).unwrap_or(default)
    }
}

/// One `src <group> <tree> <path>` record from the shared source manifest.
struct SourceRow {
    group: String,
    tree: String,
    path: String,
}

/// `packages/rmw/xrce/xrce-sources.txt`, parsed — issue 1068.
///
/// The list of C files this backend compiles used to exist TWICE: here and in
/// `nros-rmw-xrce/CMakeLists.txt`, with a comment asserting they stayed in
/// lockstep. They did not — `NROS_LINK_IP=0` dropped the UDP transports on this
/// side and not on the CMake side, so a serial-only XRCE node could not be
/// built from C or C++. The list is now read from one file by both lanes.
///
/// The format is deliberately line-oriented and dependency-free: CMake reads
/// the same file with `file(STRINGS)`, and `cargo` is `--locked`-shimmed here,
/// so a TOML crate is not available to a build script that must also work from
/// a bare clone.
struct SourceManifest {
    /// group name → condition token, in declaration order.
    groups: Vec<(String, String)>,
    rows: Vec<SourceRow>,
}

impl SourceManifest {
    fn read(path: &std::path::Path) -> Self {
        let text = fs::read_to_string(path).unwrap_or_else(|e| {
            panic!(
                "nros-rmw-xrce-cffi: cannot read the shared XRCE source manifest {} ({e}). It is \
                 tracked in-repo; a missing one means the checkout is incomplete.",
                path.display()
            )
        });
        let mut groups: Vec<(String, String)> = Vec::new();
        let mut rows = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.as_slice() {
                ["group", name, cond] => {
                    if groups.iter().any(|(g, _)| g == name) {
                        panic!(
                            "{}:{}: group `{name}` declared twice",
                            path.display(),
                            n + 1
                        );
                    }
                    groups.push(((*name).to_string(), (*cond).to_string()));
                }
                ["src", group, tree, rel] => rows.push(SourceRow {
                    group: (*group).to_string(),
                    tree: (*tree).to_string(),
                    path: (*rel).to_string(),
                }),
                _ => panic!(
                    "{}:{}: expected `group <name> <condition>` or `src <group> <tree> <path>`, \
                     got `{line}`",
                    path.display(),
                    n + 1
                ),
            }
        }
        Self { groups, rows }
    }

    fn condition_of<'a>(&'a self, group: &str, path: &std::path::Path) -> &'a str {
        self.groups
            .iter()
            .find(|(g, _)| g == group)
            .map(|(_, c)| c.as_str())
            .unwrap_or_else(|| {
                panic!(
                    "{}: source names group `{group}`, which no `group` line declares",
                    path.display()
                )
            })
    }
}

/// `value <template> <token> <literal>` — a fixed `@token@` substitution.
struct ValueRow {
    template: String,
    token: String,
    literal: String,
}

/// `knob <template> <token> <env> <default> <min>` — a tunable substitution.
struct KnobRow {
    template: String,
    token: String,
    env: String,
    default: usize,
    min: usize,
}

/// `flag <template> <token> <condition>` — a `#cmakedefine` toggle.
struct FlagRow {
    template: String,
    token: String,
    condition: String,
}

/// `define <macro> <env> <min>` — a `-D` on the backend compile. No default
/// column by design: `nros-rmw-xrce/src/internal.h` holds it in an `#ifndef`.
struct DefineRow {
    macro_name: String,
    env: String,
    min: usize,
}

/// `packages/rmw/xrce/xrce-config.txt`, parsed — phase-420 W9.
///
/// Sibling of [`SourceManifest`]: that one answers "which files", this one
/// "with what values". Both lanes read both, and for the same reason — the
/// values used to exist TWICE (here, and as `set(UCLIENT_…)` plus
/// `configure_file` in `nros-rmw-xrce/CMakeLists.txt`) with nothing but
/// proximity holding them together. See the file's own header for the format,
/// the knob ladder, and the one rung this lane has that the other cannot.
struct ConfigManifest {
    values: Vec<ValueRow>,
    knobs: Vec<KnobRow>,
    flags: Vec<FlagRow>,
    defines: Vec<DefineRow>,
}

impl ConfigManifest {
    fn read(path: &std::path::Path) -> Self {
        let text = fs::read_to_string(path).unwrap_or_else(|e| {
            panic!(
                "nros-rmw-xrce-cffi: cannot read the shared XRCE config manifest {} ({e}). It is \
                 tracked in-repo; a missing one means the checkout is incomplete.",
                path.display()
            )
        });
        let mut m = Self {
            values: Vec::new(),
            knobs: Vec::new(),
            flags: Vec::new(),
            defines: Vec::new(),
        };
        let num = |field: &str, n: usize| -> usize {
            field.parse().unwrap_or_else(|_| {
                panic!("{}:{}: `{field}` is not a number", path.display(), n + 1)
            })
        };
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.as_slice() {
                ["value", template, token, literal] => m.values.push(ValueRow {
                    template: (*template).to_string(),
                    token: (*token).to_string(),
                    literal: (*literal).to_string(),
                }),
                ["knob", template, token, env, default, min] => m.knobs.push(KnobRow {
                    template: (*template).to_string(),
                    token: (*token).to_string(),
                    env: (*env).to_string(),
                    default: num(default, n),
                    min: num(min, n),
                }),
                ["flag", template, token, condition] => m.flags.push(FlagRow {
                    template: (*template).to_string(),
                    token: (*token).to_string(),
                    condition: (*condition).to_string(),
                }),
                ["define", macro_name, env, min] => m.defines.push(DefineRow {
                    macro_name: (*macro_name).to_string(),
                    env: (*env).to_string(),
                    min: num(min, n),
                }),
                _ => panic!(
                    "{}:{}: expected `value <template> <token> <literal>`, \
                     `knob <template> <token> <env> <default> <min>`, \
                     `flag <template> <token> <condition>` or \
                     `define <macro> <env> <min>`, got `{line}`",
                    path.display(),
                    n + 1
                ),
            }
        }
        if m.values.is_empty() && m.knobs.is_empty() && m.flags.is_empty() {
            panic!(
                "{}: no substitutions at all — manifest drift",
                path.display()
            );
        }
        m
    }

    fn values_for(&self, template: &str) -> impl Iterator<Item = &ValueRow> {
        self.values.iter().filter(move |r| r.template == template)
    }

    fn knobs_for(&self, template: &str) -> impl Iterator<Item = &KnobRow> {
        self.knobs.iter().filter(move |r| r.template == template)
    }

    fn flags_for(&self, template: &str) -> impl Iterator<Item = &FlagRow> {
        self.flags.iter().filter(move |r| r.template == template)
    }
}

// ---------------------------------------------------------------------------
// phase-454 W6.b — what this image's own declarations imply for the XRCE pools.
//
// RFC-0100 D5: "the backend owns its formula, in its own build". So the
// arithmetic is here, beside the `cc::Build` that applies it, rather than in the
// shared reader — adding a fifth backend must touch no shared code, and a
// maintainer of this backend must not have to read another crate to find out
// how its buffers are sized.
//
// D2 gives the shape, one line per pool:
//
//   pool_bytes = COUNT(class) x SLOTS(class) x SLOT_BYTES(class) + fixed
//
//   reliable stream buffers  COUNT 1 per session  SLOTS history   SLOT_BYTES MTU
//   subscriber slots         COUNT subscriptions  SLOTS ring depth SLOT_BYTES bound
//
// The COUNT terms are already derived, on a road that predates this one
// (`NROS_XRCE_MAX_SUBSCRIBERS` and its two siblings, issue 1033, where ZERO is
// the answer and worth 33,296 bytes a slot). What this adds is the other two
// factors.
// ---------------------------------------------------------------------------

use nros_sizing_descriptor::{Basis, Endpoint, EndpointKind, Reliability, SizingDescriptor};
use std::collections::BTreeMap;

// The 4-byte CDR header `internal.h` names, and `xrce_stage_inbound` refuses a
// payload unless `len + header <= cap` — so a buffer sized at the bound alone
// is four bytes short of every message that actually reaches the bound.
const CDR_HEADER_LEN: usize = 4;

/// Issue 2978 -- the largest receive entry a sample can fill, mirroring
/// `XRCE_LARGEST_STAGED_SAMPLE` / `_REPLY` in `nros-rmw-xrce/src/internal.h`:
/// the Agent counts a DATA submessage and its 4-byte subheader in 16 bits, 4
/// more are the object request, and the receive path puts the 4-byte CDR
/// header back; a reply's 24-byte SampleIdentity shares the same length. The
/// header REFUSES a stated buffer
/// above these; a DERIVED one is clamped to them, since a declared type whose
/// bound is larger still has samples the wire carries, and none above it.
const LARGEST_STAGED_SAMPLE: usize = 65_535 - 4 - 4 + CDR_HEADER_LEN;
const LARGEST_STAGED_REPLY: usize = LARGEST_STAGED_SAMPLE - 24;

// phase-556 W11 -- the wire bound of `rosgraph_msgs/msg/Clock`: one
// `builtin_interfaces/Time`, an `int32` and a `uint32`.
const CLOCK_SAMPLE_BOUND: usize = 8;

// The reliable streams' history when no endpoint declares reliable delivery.
//
// Not zero, and the reason is in `internal.h` beside the knob: both reliable
// streams stay LIVE on a best-effort-only image, because every control message
// this backend sends rides the output reliable stream and `uxr_buffer_request_data`
// names the input reliable stream as the Agent's delivery stream for every
// reader whatever its QoS. A declaration about DATA delivery is not a licence to
// make session setup lossy. Four is the protocol floor the header's `#error`
// states (reliable retransmit headroom), and upstream splits the buffer into
// `history` blocks, so an MTU-sized message still fits at 4.
const RELIABLE_CONTROL_HISTORY: usize = 4;

// Both buffers, at the default history and the default MTU — the number a
// declaration is worth, quoted in the refusal that says so.
const RELIABLE_STREAM_SAVING_BYTES: usize = 2 * (16 - RELIABLE_CONTROL_HISTORY) * 4096;

const ENV_STREAM_HISTORY: &str = "NROS_XRCE_STREAM_HISTORY";
const ENV_SUBSCRIBER_BUFFER: &str = "NROS_XRCE_SUBSCRIBER_BUFFER_BYTES";
const ENV_SUBSCRIBER_RING_DEPTH: &str = "NROS_XRCE_SUBSCRIBER_RING_DEPTH";
// Issue 1722 — bound to `XRCE_PARAM_REQUEST_BYTES` by `xrce-config.txt`. The
// backend-neutral knob, not an XRCE one: nros-node checks a statement of it.
const ENV_PARAM_REQUEST: &str = "NROS_PARAMS_SERVICE_INBOX_BYTES";
// Issue 1743 — the service-server slot count. The two facts that complete it
// with the runtime's own parameter and lifecycle servers are the descriptor's.
const ENV_SERVICE_SERVERS: &str = "NROS_XRCE_MAX_SERVICE_SERVERS";
/// `XRCE_MAX_SERVICE_SERVERS`'s default in `nros-rmw-xrce/src/internal.h`: the
/// application's slots when nothing states how many it serves (issue 2482).
const HEADER_SERVICE_SERVERS: usize = 4;
// phase-400 W6 — the service-client slot count, the last of issue 1033's three.
const ENV_SERVICE_CLIENTS: &str = "NROS_XRCE_MAX_SERVICE_CLIENTS";
// Issue 1808 — the bytes one service-client reply slot holds.
const ENV_SERVICE_REPLY: &str = "NROS_XRCE_SERVICE_REPLY_BUFFER_BYTES";
// Issue 1808 — the builtin family's share of the service-server slots, and the
// bytes one application-family request slot holds once the two are split.
const ENV_BUILTIN_SERVERS: &str = "NROS_XRCE_BUILTIN_SERVICE_SERVERS";
const ENV_SERVICE_REQUEST: &str = "NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES";

/// Rung 3.5 of the ladder in `packages/rmw/xrce/xrce-config.txt`.
///
/// Keyed on the ENV name a `define` row carries, never on the C macro: the
/// macro is a configuration value and `check-xrce-config-manifest` refuses a
/// lane that states one of its own (phase-420 W9). The env name is the row's
/// own field, so this is a lookup into the manifest rather than a second copy
/// of it.
#[derive(Default)]
struct XrceDemand {
    values: BTreeMap<&'static str, usize>,
    /// What was NOT derived, and why. D6: *"always the safe direction and
    /// always loud — the build prints what declaring would save"*.
    notes: Vec<String>,
}

impl XrceDemand {
    /// The value this image's declarations imply for `env`, if any.
    fn for_knob(&self, env: &str) -> Option<usize> {
        self.values.get(env).copied()
    }

    fn note(&mut self, what: impl Into<String>) {
        self.notes.push(what.into());
    }

    fn report(&self) {
        for n in &self.notes {
            println!("cargo::warning=nros-rmw-xrce: {n}");
        }
    }

    fn derive(desc: Option<&SizingDescriptor>) -> Self {
        Self::derive_stated(desc, false)
    }

    /// [`Self::derive`], told whether `NROS_PARAMS_SERVICE_INBOX_BYTES` was stated (issue 1722).
    fn derive_stated(desc: Option<&SizingDescriptor>, param_inbox_stated: bool) -> Self {
        let mut d = Self::default();
        // No descriptor: nobody ran `nros sync` for this image. Every number
        // below stays exactly where it was before this wave — the acceptance
        // criterion, not a convenience.
        let Some(desc) = desc else {
            return d;
        };
        // Issue 1722 — FIRST, and outside the endpoint-QoS gates below: the
        // parameter family's request size is a property of the declared
        // PARAMETERS, which `[params]` states whatever the endpoints say.
        d.derive_param_request(desc, param_inbox_stated);
        // phase-400 W6 — a COUNT, like the param request outside the QoS
        // gates below: what the image opens does not depend on what its
        // endpoints say about delivery.
        d.derive_service_clients(desc);
        // Issue 1808 — the reply slot's size is a property of the declared
        // clients' TYPES, so it sits beside their count, outside the QoS gates.
        d.derive_service_reply(desc);

        // A `closure` basis describes every type the link closure can reach,
        // not the set this image creates. D6 forbids silently widening it, and
        // it cuts both ways here: sizing a POOL from the closure over-states,
        // while sizing a QoS-gated buffer from it can UNDER-state, because a
        // closure row carries no endpoint's QoS.
        if !desc.meta.basis.describes_image() {
            // History: RFC-0100 D6.
            d.note(format!(
                "the sizing descriptor states `basis = {}`, which describes the link closure \
                 rather than what this image creates, so no pool is derived from it",
                desc.meta.basis
            ));
            return d;
        }
        // "Absence is not zero" — D6's second trigger. An endpoint that stated
        // no QoS at all is one whose reliability and depth this table cannot
        // speak for, and both derivations below are ALL-endpoint predicates.
        match desc.meta.undeclared_endpoints().get() {
            Some(0) => {}
            Some(n) => {
                d.note(format!(
                    "{n} endpoint(s) declare no QoS at all, so this image's reliability and \
                     depth are not attributable and the XRCE pools keep their defaults. \
                     Declaring them is worth up to {RELIABLE_STREAM_SAVING_BYTES} bytes of \
                     session heap"
                ));
                return d;
            }
            None => {
                d.note(
                    "the sizing descriptor refuses `undeclared_endpoints`, so it cannot say \
                     whether an endpoint stayed silent; the XRCE pools keep their defaults",
                );
                return d;
            }
        }
        if desc.endpoints.is_empty() {
            return d;
        }

        d.derive_stream_history(desc);
        d.derive_subscriber_family(desc);
        d
    }

    /// Issue 1722 — the parameter family's largest request.
    ///
    /// Every service server's request lands in `XRCE_SERVICE_REQUEST_BUFFER_SIZE`,
    /// and the parameter services are servers like any other. Measured on main
    /// (`features` workspace, `linux_rust_params_xrce`, 25 declared integers
    /// with 35-byte names): a stock `set_parameters` naming them (~2.4 KB) was
    /// dropped by the 1,024-byte default, though the contract had priced it.
    ///
    /// The price is the SHARED arithmetic
    /// (`nros_sizing_descriptor::param_request_max_from`, also zenoh's), never
    /// a copy (issue 1025). What this backend does with it is its own (D5): it
    /// becomes `XRCE_PARAM_REQUEST_BYTES`, which `internal.h` takes as a
    /// floor-respecting RAISE of the request buffer and a refusal of a stated
    /// buffer below it.
    ///
    /// A declaration this crate cannot price (a string or array parameter: its
    /// size depends on the store's caps, which only nros-params knows) REFUSES
    /// the build unless `NROS_PARAMS_SERVICE_INBOX_BYTES` states the size — the
    /// same refusal and the same knob as zenoh's (issue 1352), because guessing
    /// is exactly how the measured request was dropped. No declaration at all
    /// derives nothing: the default stands, as before, and the build says so.
    fn derive_param_request(&mut self, desc: &SizingDescriptor, stated: bool) {
        if stated {
            return;
        }
        let Some(shape) = desc
            .params
            .service_shape()
            .into_stated()
            .filter(|s| !s.trim().is_empty())
        else {
            // Nothing declared, nothing priced: the default stands, as before.
            // Not a build note — most images serve no parameters, and an
            // oversized request is still logged at runtime as an inbox
            // overflow naming this backend's knob (nros-node).
            return;
        };
        if let Some(n) = param_request_verdict(&shape) {
            self.values.insert(ENV_PARAM_REQUEST, n);
        }
    }

    /// Issue 1743 — the service-server slots: the application's servers plus
    /// the runtime's parameter and lifecycle servers.
    ///
    /// A ROS parameter or lifecycle service is a served endpoint like any
    /// other and takes an `xrce_service_server_slot`. Every road derives it
    /// here, the Zephyr west road included since issue 3021: that road used to
    /// state it from `NROS_DERIVED_MAX_QUERYABLES`, zenoh's count, which since
    /// phase-554 W4 prices a lifecycle machine at ONE shared queryable, so two
    /// managed parameter nodes got 16 slots for 22 servers. Before issue 1743
    /// the cargo and CMake roads derived nothing at all, so a param +
    /// lifecycle image (11 servers) built against the header's 4 and died at
    /// boot registering the fifth.
    ///
    /// The two halves come from where they are known, and are SUMMED here
    /// rather than by a producer, because no producer sees both:
    ///
    /// * the APPLICATION's: `[image] service_server_queryables` (declared
    ///   servers plus three per action server — the producer's expansion);
    /// * the RUNTIME's: `nros_sizing_descriptor::infra::infra_service_servers`
    ///   over the two `NROS_DECLARED_*` facts — the SAME arithmetic zenoh's
    ///   queryable table uses, so the two backends cannot price the same
    ///   servers differently (issue 1025's rule).
    ///
    /// Only beside a STATED infrastructure fact (issue 1655's pairing). The
    /// Zephyr west road names a descriptor and carries no fact; its knob is
    /// stated by the resolver, and reading an absent fact as "every family
    /// present" here would only be a second, larger answer below it.
    ///
    /// Issue 2482 -- and a build with no fact at all keeps the header's
    /// default, deliberately, unlike zenoh's hosted guess: `just check
    /// rmw-xrce`'s CMake harness compiles the backend at the header's values
    /// and links this crate's bare-build archive, so a bare-build value other
    /// than the header's splits one struct across two layouts (measured: the
    /// harness's service and reply tests failed, others segfaulted). Every
    /// `nros build` road that knows a family states it (the owned-entry road
    /// since this issue), so the measured image reaches the branches below.
    ///
    /// UNFLOORED (D7, issue 1033): an image with no servers derives 0, which is
    /// the answer — the slot array is gone and the heap gets its bytes back.
    /// A stated knob still wins, as for every row (rungs 1-3 beat 3.5).
    fn derive_service_servers(
        &mut self,
        desc: Option<&SizingDescriptor>,
        infra: Option<&str>,
        nodes: Option<&str>,
        lifecycle_nodes: Option<&str>,
        hosted: bool,
    ) {
        use nros_sizing_descriptor::infra::{
            infra_service_servers, infra_service_servers_with, per_node_term_is_unknown, stated,
        };
        if stated(infra).is_none() {
            return;
        }
        // The floor for a guessed per-node term on a HOSTED target: every
        // runtime family on one node (the shared rule's undeclared reading,
        // so the same constants), plus the header's own slots for the
        // application -- what zenoh's hosted guess buys, priced in this
        // backend's slots.
        let undeclared = hosted.then(|| infra_service_servers(None, None) + HEADER_SERVICE_SERVERS);
        let runtime = infra_service_servers_with(infra, nodes, lifecycle_nodes);
        // Issue 2482 -- the families are stated and the node count is not, so
        // `runtime` priced ONE node: never below the undeclared budget, and no
        // builtin split (its share would be the same guess).
        let guessed = per_node_term_is_unknown(infra, nodes);
        let at_least = |n: usize| match (guessed, undeclared) {
            (true, Some(u)) => n.max(u),
            _ => n,
        };
        match desc.and_then(|d| d.image.service_server_queryables().stated().copied()) {
            Some(app) => {
                self.values
                    .insert(ENV_SERVICE_SERVERS, at_least(app + runtime));
                if guessed {
                    return;
                }
                // Issue 1808 — and which of them are the runtime's, so the
                // application's slots can be sized from its own requests.
                self.values.insert(ENV_BUILTIN_SERVERS, runtime);
                if let Some(desc) = desc {
                    self.derive_service_request(desc, app);
                }
            }
            // Issue 2482 -- the runtime half is known and the application half
            // is not. Keeping the header's 4 (issue 1743's choice) is a boot
            // failure for ANY parameter or lifecycle image, since either family
            // alone needs at least 5; so the runtime's servers PLUS the
            // header's own slots, the same shape as zenoh's undeclared
            // application headroom.
            None if runtime > 0 => {
                self.values.insert(
                    ENV_SERVICE_SERVERS,
                    at_least(runtime + HEADER_SERVICE_SERVERS),
                );
            }
            None => {}
        }
    }

    /// phase-400 W6 — the service-client slots, from the image's declared
    /// clients (`nros_sizing_descriptor::infra::service_client_slots`: each
    /// action client opens three). Issue 1033 left this the one cap of three
    /// still stated, because the raw client count under-sizes an action
    /// client; the shared rule carries that term.
    ///
    /// UNFLOORED like its two siblings: an image that opens no client derives
    /// 0 and the slot array goes. Either count unstated derives nothing, and
    /// the header's default stands.
    fn derive_service_clients(&mut self, desc: &SizingDescriptor) {
        if let Some(n) = nros_sizing_descriptor::infra::service_client_slots(&desc.image) {
            self.values.insert(ENV_SERVICE_CLIENTS, n);
        }
    }

    /// Issue 1808 — the bytes one APPLICATION service-server request slot
    /// holds, once the builtin family has slots of its own: the largest
    /// request a declared server or action server receives (`wire_bound_bytes`,
    /// over an action's three requests), plus the CDR header.
    ///
    /// Only beside a derived split ([`Self::derive_service_servers`] is the one
    /// caller): without it the parameter and lifecycle services share these
    /// slots, and their requests appear in no `[[endpoint]]` row. One unpriced
    /// server row refuses, loudly. `app == 0` derives nothing: no slot exists.
    fn derive_service_request(&mut self, desc: &SizingDescriptor, app: usize) {
        if app == 0 {
            return;
        }
        let rows: Vec<&Endpoint> = desc
            .endpoints
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    EndpointKind::ServiceServer | EndpointKind::ActionServer
                )
            })
            .collect();
        // The rows must account for EVERY application server: a component
        // whose declarations are not stated counts in `service_server_queryables`
        // and writes no row, and a maximum over the rows that exist is then an
        // under-size for the one that does not. Three slots per action server,
        // the producer's expansion.
        let covered: usize = rows
            .iter()
            .map(|e| {
                if e.kind == EndpointKind::ActionServer {
                    3
                } else {
                    1
                }
            })
            .sum();
        if covered != app {
            self.note(format!(
                "the sizing descriptor's server rows account for {covered} of the                  {app} application service-server slot(s), so {ENV_SERVICE_REQUEST} keeps                  its header default: a request size over the rows that exist bounds                  nothing about the ones that do not"
            ));
            return;
        }
        let mut bound = 0usize;
        for e in rows {
            let Some(b) = e.wire_bound_bytes().get() else {
                self.note(format!(
                    "{} `{}` states no `wire_bound_bytes` ({}), so {ENV_SERVICE_REQUEST} keeps                      its header default: every application server slot shares the size",
                    e.kind.tag(),
                    e.topic,
                    e.wire_bound_bytes().refusal().unwrap_or("nothing derived it")
                ));
                return;
            };
            bound = bound.max(b);
        }
        self.values.insert(
            ENV_SERVICE_REQUEST,
            (bound + CDR_HEADER_LEN).min(LARGEST_STAGED_SAMPLE),
        );
    }

    /// Issue 1808 — a STATED server total leaves the split underived: the
    /// derived builtin share is a part of the DERIVED total, and against a
    /// smaller stated one it would be refused (`internal.h`), failing an image
    /// that built before. With the split goes the request size sized for it.
    fn keep_stated_server_total(&mut self) {
        if self.values.remove(ENV_BUILTIN_SERVERS).is_some() {
            self.values.remove(ENV_SERVICE_REQUEST);
            self.note(format!(
                // issue 1808.
                "{ENV_SERVICE_SERVERS} is stated, so the parameter / lifecycle services share                  the application's service-server slots and {ENV_SERVICE_REQUEST} is not                  derived down. Leave it unset to derive both"
            ));
        }
    }

    /// Issue 1808 — the bytes one service-client reply slot holds: the largest
    /// reply any declared client receives (`[[endpoint]] reply_bound_bytes`,
    /// over an action client's three responses), plus the CDR encapsulation
    /// header the slot stores with the payload, as the subscriber ring's entry.
    ///
    /// Every client slot shares the size, so ONE unpriced reply refuses the
    /// derivation and the header's default stands, loudly. No client derives
    /// nothing: the slot COUNT is then 0 and the size prices no array.
    ///
    /// Not floored at the header's 1,024 either way. A small reply shrinks
    /// the slot, and a reply above the default RAISES it, where it used to be
    /// dropped as an overflow on arrival; the fragment-window `#error` in
    /// `internal.h` still refuses one the reliable stream cannot reassemble.
    fn derive_service_reply(&mut self, desc: &SizingDescriptor) {
        let clients: Vec<&Endpoint> = desc
            .endpoints
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    EndpointKind::ServiceClient | EndpointKind::ActionClient
                )
            })
            .collect();
        if clients.is_empty() {
            return;
        }
        let mut bound = 0usize;
        for e in &clients {
            let Some(b) = e.reply_bound_bytes().get() else {
                self.note(format!(
                    "{} `{}` states no `reply_bound_bytes` ({}), so {ENV_SERVICE_REPLY} keeps                      its header default: every client slot shares the size",
                    e.kind.tag(),
                    e.topic,
                    e.reply_bound_bytes()
                        .refusal()
                        .unwrap_or("this descriptor predates the field; run `nros configure`")
                ));
                return;
            };
            bound = bound.max(b);
        }
        self.values.insert(
            ENV_SERVICE_REPLY,
            (bound + CDR_HEADER_LEN).min(LARGEST_STAGED_REPLY),
        );
    }

    /// Reliability gates the two reliable stream buffers.
    ///
    /// The predicate is ALL, and "undeclared implies reliable" is what makes it
    /// the safe direction: an endpoint whose reliability nobody stated keeps
    /// the full history, so the saving needs a declaration rather than a
    /// silence.
    ///
    /// Services and actions count as reliable without asking. A ROS service is
    /// reliable by construction and an action expands into services — so a row
    /// of either kind means this stream carries traffic that must be
    /// retransmitted, which is exactly what phase 130.4's default of 16 was
    /// measured for (feedback + result + status_array + replies fanned out
    /// inside one user handler).
    fn derive_stream_history(&mut self, desc: &SizingDescriptor) {
        let is_best_effort = |e: &Endpoint| {
            matches!(e.kind, EndpointKind::Publisher | EndpointKind::Subscription)
                && e.reliability().stated() == Some(&Reliability::BestEffort)
        };
        if desc.endpoints.iter().all(is_best_effort) {
            self.values
                .insert(ENV_STREAM_HISTORY, RELIABLE_CONTROL_HISTORY);
            return;
        }
        // One declaration away from the saving: every endpoint that DID state a
        // reliability said best_effort, and the rest said nothing. Worth a line,
        // because this is the largest single number in the backend and nothing
        // else would tell them.
        let stated_any = desc.endpoints.iter().any(|e| e.reliability().is_stated());
        let none_reliable = desc
            .endpoints
            .iter()
            .all(|e| e.reliability().stated() != Some(&Reliability::Reliable));
        let pubsub_only = desc
            .endpoints
            .iter()
            .all(|e| matches!(e.kind, EndpointKind::Publisher | EndpointKind::Subscription));
        if stated_any && none_reliable && pubsub_only {
            // History: RFC-0100 D6.
            self.note(format!(
                "no endpoint declares `reliability = reliable` and some declare nothing, so \
                 both reliable stream buffers keep the full history — an undeclared \
                 reliability is assumed reliable. Declaring `best_effort` on \
                 every endpoint is worth {RELIABLE_STREAM_SAVING_BYTES} bytes of session heap"
            ));
        }
    }

    /// The subscriber pool's two remaining factors, TOGETHER or not at all.
    ///
    /// The coupling is the whole reason this cannot make an image bigger. The
    /// pool is one product (D2) and the two factors move in opposite directions
    /// on a typical image: a declared `std_msgs/msg/String` prices its entry at
    /// 1,174 bytes against the literal 1,024, while a declared `depth = 10`
    /// prices the ring at 10 entries against the literal 32. Taking the first
    /// without the second is a 15% GROWTH; taking both is a 64% saving. A pool
    /// sized from one declaration and one literal describes no image at all.
    ///
    /// Refused outright when the image declares an action of either role: an
    /// action client opens a subscription underneath itself that no
    /// `[[endpoint]]` row itemises, so the maximum over the declared
    /// subscriptions would be short for it — the UNDER direction, which is the
    /// one that ships a runtime failure (issue 1319's lesson, one pool over).
    fn derive_subscriber_family(&mut self, desc: &SizingDescriptor) {
        let subs: Vec<&Endpoint> = desc
            .endpoints
            .iter()
            .filter(|e| e.kind == EndpointKind::Subscription)
            .collect();
        // No subscriptions: no demand. The slot COUNT is already derived to 0
        // on the other road, so the array is gone and its entry size prices
        // nothing. D7 — an abstention, not a floor.
        if subs.is_empty() {
            return;
        }
        if desc.endpoints.iter().any(|e| {
            matches!(
                e.kind,
                EndpointKind::ActionServer | EndpointKind::ActionClient
            )
        }) {
            self.note(
                "this image declares an action, which opens subscriptions the endpoint table \
                 does not itemise, so the subscriber ring keeps its default size and depth \
                 rather than being sized from the declared subscriptions alone",
            );
            return;
        }

        let mut bound = 0usize;
        let mut depth = 0usize;
        for e in &subs {
            let (Some(b), Some(n)) = (e.wire_bound_bytes().get(), e.depth().get()) else {
                self.note(format!(
                    "subscription `{}` states {}, so the subscriber ring keeps its defaults: \
                     the pool is COUNT x DEPTH x BOUND and half a formula prices no image",
                    e.topic,
                    missing_half(e)
                ));
                return;
            };
            // A depth of 0 is this backend's SYSTEM_DEFAULT sentinel on the
            // wire (`session.c` leaves it unresolved so the Agent's DDS layer
            // supplies its own), not a queue of nothing. It cannot size a ring.
            if n == 0 {
                self.note(format!(
                    "subscription `{}` states `depth = 0`, which is the defer-to-the-Agent \
                     sentinel rather than a queue length, so the subscriber ring keeps its \
                     defaults",
                    e.topic
                ));
                return;
            }
            bound = bound.max(b);
            depth = depth.max(n as usize);
        }
        // phase-556 W11 -- the runtime's `/clock` subscription takes a slot of
        // this ring too (its COUNT is in the descriptor's subscriber count),
        // and no `[[endpoint]]` row itemises it. Its sample is a
        // `builtin_interfaces/Time` (two 4-byte fields) at depth 1, so the
        // entry and the ring are never sized below it. A family left unstated
        // is assumed present, as every other runtime-family reader does.
        let clock = desc
            .image
            .infra_families()
            .stated()
            .is_none_or(|f| f.switches()[3]);
        if clock {
            bound = bound.max(CLOCK_SAMPLE_BOUND);
            depth = depth.max(1);
        }
        self.values.insert(
            ENV_SUBSCRIBER_BUFFER,
            (bound + CDR_HEADER_LEN).min(LARGEST_STAGED_SAMPLE),
        );
        self.values.insert(ENV_SUBSCRIBER_RING_DEPTH, depth);
    }
}

/// Issue 1722 — the price of a well-formed `[params] service_shape`, or a
/// refusal when it declares what this crate cannot price. `None` for a
/// malformed token: nros-node owns that grammar and refuses it there.
fn param_request_verdict(shape: &str) -> Option<usize> {
    let well_formed = shape.split(',').all(|node| {
        let f: Vec<_> = node.split(':').collect();
        f.len() == 9 && f.iter().all(|v| v.trim().parse::<usize>().is_ok())
    });
    if !well_formed {
        return None;
    }
    match nros_sizing_descriptor::param_request_max_from(shape) {
        Some(n) => Some(n),
        None => panic!(
            // issue 1352.
            "\n\nnros-rmw-xrce: the contract declares this image's parameters \
             (`[params] service_shape` = `{shape}`), and at least one is a string or an \
             array. Such a request's size depends on the parameter store's caps \
             (NROS_PARAMS_MAX_STRING_VALUE_BYTES and the array caps), which only nros-params \
             resolves, so this crate cannot size the service request buffer a \
             `set_parameters` lands in.\n\
             Keeping the default would guess, and the guess was measured wrong: a \
             25-parameter `set_parameters` was dropped by the 1,024-byte buffer \
.\n\
             State NROS_PARAMS_SERVICE_INBOX_BYTES (environment, Kconfig \
             CONFIG_NROS_PARAMS_SERVICE_INBOX_BYTES, or the board's executor rung). \
             nros-node checks the statement against the request it prices from the same \
             declaration and the store's caps, and this backend sizes its request \
             buffer from it.\n"
        ),
    }
}

/// Which half of the product this endpoint is missing, in prose.
fn missing_half(e: &Endpoint) -> String {
    let mut missing = Vec::new();
    if !e.wire_bound_bytes().is_stated() {
        missing.push(match e.wire_bound_bytes().refusal() {
            Some(r) => format!("no wire bound ({r})"),
            None => "no wire bound".to_string(),
        });
    }
    if !e.depth().is_stated() {
        missing.push(match e.depth().refusal() {
            Some(r) => format!("no depth ({r})"),
            None => "no depth".to_string(),
        });
    }
    missing.join(" and ")
}

/// The descriptor this build was pointed at, or `None`.
///
/// Same three outcomes as `nros-node/build.rs` (phase-454 W4) and for the same
/// reasons: no descriptor keeps every literal, a refused field keeps its
/// literal loudly, and a descriptor that does not parse — or names a schema
/// this reader does not know — is a hard build error. A descriptor EXISTS in
/// that last case, so defaulting would size from numbers a user believes they
/// supplied.
fn sizing_descriptor() -> Option<SizingDescriptor> {
    match nros_sizing_descriptor::from_build_env() {
        Ok(d) => d,
        Err(e) => panic!("nros-rmw-xrce-cffi: {e}"),
    }
}

// --- negative controls, run on the normal path -----------------------------

fn xrce_demand_selftest() {
    use nros_sizing_descriptor::{
        History, InfraFamilies, RegistrationPath, Status,
        infra::{LIFECYCLE_SERVICE_QUERYABLES, PARAM_SERVICE_QUERYABLES},
    };

    // A descriptor shaped like a real one: contract basis, nothing undeclared.
    let image = |eps: Vec<Endpoint>| -> SizingDescriptor {
        let mut d = SizingDescriptor::new("selftest", Status::Derived, Basis::Contract);
        d.meta.set_undeclared_endpoints(Some(0));
        // A real descriptor states its runtime families; these cases are about
        // the declared endpoints, so they state none (case 13 covers `/clock`).
        d.image
            .set_infra_families(Some(InfraFamilies::from_switches(
                false, false, false, false,
            )));
        d.endpoints = eps;
        d
    };
    let endpoint = |kind: EndpointKind,
                    topic: &str,
                    rel: Option<Reliability>,
                    depth: Option<u32>,
                    bound: Option<usize>| {
        let mut e = Endpoint::new(kind, "std_msgs/msg/String", topic);
        e.set_history(Some(History::KeepLast))
            .set_reliability(rel)
            .set_depth(depth)
            .set_wire_bound_bytes(bound)
            // phase-456 W8 collapsed the five rows to three. ~~`rust_typed_schemaless`~~
            // was "no bound reachable at this site", which is `Unbounded` — the
            // row this selftest wants, because it is the one that claims the
            // closure buffer and so derives a demand to assert against.
            .set_registration_path(Some(RegistrationPath::Unbounded));
        e
    };
    let be = Some(Reliability::BestEffort);

    // 1. No descriptor derives nothing. Every existing image builds unchanged.
    let none = XrceDemand::derive(None);
    assert!(
        none.values.is_empty(),
        "a build with no descriptor must move no knob"
    );
    assert!(none.notes.is_empty(), "and must say nothing about it");

    // 2. Best-effort-only pub/sub: the reliable streams drop to the protocol
    //    floor. The wave's headline number.
    let d = XrceDemand::derive(Some(&image(vec![
        endpoint(EndpointKind::Publisher, "/chatter", be, Some(1), Some(1170)),
        endpoint(EndpointKind::Subscription, "/echo", be, Some(1), Some(1170)),
    ])));
    assert_eq!(
        d.for_knob(ENV_STREAM_HISTORY),
        Some(RELIABLE_CONTROL_HISTORY),
        "every endpoint declared best_effort, so the reliable streams carry control only"
    );

    // 3. ONE reliable endpoint and the whole image pays, because one stream
    //    serves them all.
    let d = XrceDemand::derive(Some(&image(vec![
        endpoint(EndpointKind::Publisher, "/chatter", be, Some(1), Some(1170)),
        endpoint(
            EndpointKind::Subscription,
            "/echo",
            Some(Reliability::Reliable),
            Some(1),
            Some(1170),
        ),
    ])));
    assert_eq!(d.for_knob(ENV_STREAM_HISTORY), None);

    // 4. Undeclared reliability is ASSUMED RELIABLE — the safe direction. A
    //    mutation to "assume best_effort" is a silent under-size on the one
    //    path that retransmits, and it would pass tests 2 and 3.
    let d = XrceDemand::derive(Some(&image(vec![
        endpoint(EndpointKind::Publisher, "/chatter", be, Some(1), Some(1170)),
        endpoint(
            EndpointKind::Subscription,
            "/echo",
            None,
            Some(1),
            Some(1170),
        ),
    ])));
    assert_eq!(d.for_knob(ENV_STREAM_HISTORY), None);
    assert!(
        d.notes.iter().any(|n| n.contains("assumed reliable")),
        "and it says so: {:?}",
        d.notes
    );

    // 5. A service is reliable by construction, so a service image keeps the
    //    full history even with best_effort on everything it declares.
    let d = XrceDemand::derive(Some(&image(vec![endpoint(
        EndpointKind::ServiceServer,
        "/add",
        be,
        Some(10),
        Some(64),
    )])));
    assert_eq!(d.for_knob(ENV_STREAM_HISTORY), None);

    // 6. The subscriber family: both factors, from the declaration.
    let d = XrceDemand::derive(Some(&image(vec![
        endpoint(EndpointKind::Subscription, "/a", be, Some(10), Some(1170)),
        endpoint(EndpointKind::Subscription, "/b", be, Some(4), Some(96)),
    ])));
    assert_eq!(
        d.for_knob(ENV_SUBSCRIBER_BUFFER),
        Some(1170 + CDR_HEADER_LEN),
        "the entry must hold the largest declared payload PLUS its CDR header"
    );
    assert_eq!(
        d.for_knob(ENV_SUBSCRIBER_RING_DEPTH),
        Some(10),
        "the ring must hold the deepest declared queue"
    );

    // 7. THE COUPLING. Bounds without depths derives NEITHER. Mutating this to
    //    emit the buffer alone makes the pool 15% LARGER than the defaults it
    //    replaced (1,174 x 32 against 1,024 x 32) — a regression that builds,
    //    boots and passes every knob gate.
    let d = XrceDemand::derive(Some(&image(vec![endpoint(
        EndpointKind::Subscription,
        "/a",
        be,
        None,
        Some(1170),
    )])));
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_BUFFER), None);
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_RING_DEPTH), None);
    // The reliability half is a different fact and must NOT be degraded by it
    // — D6: a refusal "never degrades another consumer's facts".
    assert_eq!(
        d.for_knob(ENV_STREAM_HISTORY),
        Some(RELIABLE_CONTROL_HISTORY)
    );

    // 8. An action opens subscriptions this table does not itemise.
    let d = XrceDemand::derive(Some(&image(vec![
        endpoint(EndpointKind::Subscription, "/a", be, Some(10), Some(1170)),
        endpoint(EndpointKind::ActionClient, "/fib", be, Some(10), Some(96)),
    ])));
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_BUFFER), None);
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_RING_DEPTH), None);

    // 9. "Absence is not zero": one silent endpoint refuses every derivation,
    //    including the reliability one the others would have satisfied.
    let mut d9 = image(vec![endpoint(
        EndpointKind::Subscription,
        "/a",
        be,
        Some(10),
        Some(1170),
    )]);
    d9.meta.set_undeclared_endpoints(Some(1));
    let d = XrceDemand::derive(Some(&d9));
    assert!(d.values.is_empty(), "{:?}", d.values);
    assert!(!d.notes.is_empty(), "and it is loud about it");

    // 10. A closure basis sizes nothing.
    let mut d10 = image(vec![endpoint(
        EndpointKind::Subscription,
        "/a",
        be,
        Some(10),
        Some(1170),
    )]);
    d10.meta.basis = Basis::Closure;
    assert!(XrceDemand::derive(Some(&d10)).values.is_empty());

    // 11. Zero survives unfloored (D7, issues 1015/1033). An empty message is
    //     the CDR header and nothing else, and the floor that keeps that legal
    //     lives at the array rather than here.
    let d = XrceDemand::derive(Some(&image(vec![endpoint(
        EndpointKind::Subscription,
        "/tick",
        be,
        Some(1),
        Some(0),
    )])));
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_BUFFER), Some(CDR_HEADER_LEN));
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_RING_DEPTH), Some(1));

    // 14. Issue 2978 -- a declared bound past what one DATA submessage carries
    //     derives the largest entry a sample can fill, never more (the header
    //     refuses a buffer above it), and the boundary itself is kept exact.
    let big = |bound: usize| {
        XrceDemand::derive(Some(&image(vec![endpoint(
            EndpointKind::Subscription,
            "/image",
            be,
            Some(1),
            Some(bound),
        )])))
        .for_knob(ENV_SUBSCRIBER_BUFFER)
    };
    assert_eq!(big(65_527), Some(65_531), "the largest sample, exact");
    assert_eq!(big(65_528), Some(LARGEST_STAGED_SAMPLE));
    assert_eq!(big(1 << 20), Some(LARGEST_STAGED_SAMPLE));

    // 13. phase-556 W11 -- the runtime's `/clock` subscription (the `clock`
    //     family) is never left without a ring slot or an entry that holds a
    //     Clock sample, and an UNSTATED family is assumed present.
    let tiny = || {
        image(vec![endpoint(
            EndpointKind::Subscription,
            "/tick",
            be,
            Some(1),
            Some(0),
        )])
    };
    let mut d13 = tiny();
    d13.image
        .set_infra_families(Some(InfraFamilies::from_switches(
            false, false, false, true,
        )));
    let d = XrceDemand::derive(Some(&d13));
    assert_eq!(
        d.for_knob(ENV_SUBSCRIBER_BUFFER),
        Some(CLOCK_SAMPLE_BOUND + CDR_HEADER_LEN)
    );
    assert_eq!(d.for_knob(ENV_SUBSCRIBER_RING_DEPTH), Some(1));
    let mut d13u = tiny();
    d13u.image.set_infra_families(None);
    assert_eq!(
        XrceDemand::derive(Some(&d13u)).for_knob(ENV_SUBSCRIBER_BUFFER),
        Some(CLOCK_SAMPLE_BOUND + CDR_HEADER_LEN),
        "an unstated family is priced as present"
    );

    // 12. Issue 1722 — declared parameters price the family's request, and
    //     the price is derived even when the ENDPOINTS keep the image off every
    //     other derivation (an undeclared endpoint returns early above).
    let mut d12 = image(vec![]);
    d12.meta.set_undeclared_endpoints(Some(1));
    d12.params
        .set_service_shape(Some("27:904:0:0:0:0:0:0:0".into()));
    assert_eq!(
        XrceDemand::derive(Some(&d12)).for_knob(ENV_PARAM_REQUEST),
        Some(2564),
        "the measured image: 25 named integers + 2, ~2.4 KB set_parameters"
    );
    // ...a statement of NROS_PARAMS_SERVICE_INBOX_BYTES leaves it to the statement...
    assert_eq!(
        XrceDemand::derive_stated(Some(&d12), true).for_knob(ENV_PARAM_REQUEST),
        None
    );
    // ...nothing declared derives nothing...
    assert_eq!(
        XrceDemand::derive(Some(&image(vec![]))).for_knob(ENV_PARAM_REQUEST),
        None
    );
    // ...and a declaration this crate cannot price REFUSES rather than guessing.
    let refused = std::panic::catch_unwind(|| param_request_verdict("25:875:0:0:1:0:0:0:0"));
    let why = refused.expect_err("a string parameter must refuse, not guess");
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(why.contains("NROS_PARAMS_SERVICE_INBOX_BYTES"), "{why}");
    assert_eq!(
        param_request_verdict("not:a:token"),
        None,
        "malformed is nros-node's"
    );

    // 13. Issue 1743 — the service-server slots carry the runtime's servers.
    let servers = |app: Option<usize>, infra: Option<&str>, nodes: Option<&str>| {
        let mut d = image(vec![]);
        d.image.set_service_server_queryables(app);
        let mut x = XrceDemand::derive(Some(&d));
        x.derive_service_servers(Some(&d), infra, nodes, None, false);
        (x.for_knob(ENV_SERVICE_SERVERS), x.notes.len())
    };
    // The measured image: no application servers, both families on one node.
    assert_eq!(
        servers(Some(0), Some("param+lifecycle"), Some("1")).0,
        Some(11),
        "6 parameter + 5 lifecycle servers -- the header's 4 cannot boot this image"
    );
    // The parameter family is per node; an action server is the producer's 3.
    assert_eq!(servers(Some(3), Some("param"), Some("2")).0, Some(15));
    // No family and no servers: ZERO, unfloored (issue 1033).
    assert_eq!(servers(Some(0), Some("none"), None).0, Some(0));
    // No fact (the Zephyr west road): nothing derived, nothing said.
    assert_eq!(servers(Some(2), None, None), (None, 0));
    assert_eq!(
        servers(Some(2), Some(""), None),
        (None, 0),
        "empty is undeclared"
    );
    // A fact without the application half (issue 2482): the runtime's servers
    // plus the header's own slots. Keeping the header's 4 failed every such
    // image at its fifth runtime server.
    let (v, _) = servers(None, Some("lifecycle"), None);
    assert_eq!(
        v,
        Some(LIFECYCLE_SERVICE_QUERYABLES + HEADER_SERVICE_SERVERS)
    );
    assert_eq!(servers(None, Some("none"), None).0, None, "nothing to add");

    // 13a. Issue 2482 -- the owned-entry road: hosted, the parameter family
    //      stated, the node count refused. Measured on a two-node image: the
    //      header's 4 lost the fifth service of the FIRST node.
    let hosted = |app: Option<usize>, infra: Option<&str>, nodes: Option<&str>| {
        let mut d = image(vec![]);
        d.image.set_service_server_queryables(app);
        let mut x = XrceDemand::derive(Some(&d));
        x.derive_service_servers(Some(&d), infra, nodes, None, true);
        x
    };
    let two_nodes = 2 * PARAM_SERVICE_QUERYABLES;
    // Nothing stated at all keeps the header's default even when hosted: the
    // CMake harness compiles the backend at it and links this archive.
    assert_eq!(hosted(None, None, None).for_knob(ENV_SERVICE_SERVERS), None);
    let undeclared =
        PARAM_SERVICE_QUERYABLES + LIFECYCLE_SERVICE_QUERYABLES + HEADER_SERVICE_SERVERS;
    assert!(undeclared >= two_nodes);
    // The family stated, the node count not: never below that budget, and no
    // builtin split over a guessed share.
    let owned = hosted(None, Some("param"), None);
    assert_eq!(owned.for_knob(ENV_SERVICE_SERVERS), Some(undeclared));
    assert_eq!(owned.for_knob(ENV_BUILTIN_SERVERS), None);
    // A stated count is exact again.
    let counted = hosted(Some(0), Some("param"), Some("2"));
    assert_eq!(counted.for_knob(ENV_SERVICE_SERVERS), Some(two_nodes));
    assert_eq!(counted.for_knob(ENV_BUILTIN_SERVERS), Some(two_nodes));
    // Embedded, the family stated and the node count not: one node's servers
    // plus the header's, with no hosted floor.
    let mut d = image(vec![]);
    d.image.set_service_server_queryables(None);
    let mut x = XrceDemand::derive(Some(&d));
    x.derive_service_servers(Some(&d), Some("param"), None, None, false);
    assert_eq!(
        x.for_knob(ENV_SERVICE_SERVERS),
        Some(PARAM_SERVICE_QUERYABLES + HEADER_SERVICE_SERVERS)
    );

    // 13a. Issue 2553 -- the lifecycle family is priced per managed node:
    //      three launch-marked managed nodes register three state machines,
    //      fifteen servers, all of them the runtime's (builtin) share.
    {
        let mut d = image(vec![]);
        d.image.set_service_server_queryables(Some(0));
        let mut x = XrceDemand::derive(Some(&d));
        x.derive_service_servers(Some(&d), Some("lifecycle"), Some("3"), Some("3"), false);
        assert_eq!(x.for_knob(ENV_BUILTIN_SERVERS), Some(15));
        let mut one = XrceDemand::derive(Some(&d));
        one.derive_service_servers(Some(&d), Some("lifecycle"), Some("3"), None, false);
        assert_eq!(
            one.for_knob(ENV_BUILTIN_SERVERS),
            Some(5),
            "absent: one machine"
        );
    }
    // 13b. Issue 1808 — the split: the builtin share is the runtime's servers,
    //      and the application's request slot is its own declared servers'
    //      largest request, only when the rows account for every one of them.
    let split = |eps: Vec<Endpoint>, app: usize| {
        let mut d = image(eps);
        d.image.set_service_server_queryables(Some(app));
        let mut x = XrceDemand::derive(Some(&d));
        x.derive_service_servers(Some(&d), Some("param+lifecycle"), Some("1"), None, false);
        x
    };
    let server = |kind: EndpointKind, topic: &str, bound: Option<usize>| {
        let mut e = Endpoint::new(kind, "p/srv/S", topic);
        e.set_wire_bound_bytes(bound);
        e
    };
    let x = split(
        vec![
            server(EndpointKind::ServiceServer, "/s", Some(24)),
            server(EndpointKind::ActionServer, "/a", Some(44)),
        ],
        4,
    );
    assert_eq!(x.for_knob(ENV_SERVICE_SERVERS), Some(15));
    assert_eq!(x.for_knob(ENV_BUILTIN_SERVERS), Some(11));
    assert_eq!(
        x.for_knob(ENV_SERVICE_REQUEST),
        Some(44 + CDR_HEADER_LEN),
        "the application's slot is its own largest request, not the parameter family's"
    );
    let x = split(vec![server(EndpointKind::ServiceServer, "/s", Some(24))], 2);
    assert_eq!(
        x.for_knob(ENV_SERVICE_REQUEST),
        None,
        "a server with no row would be under-sized by a maximum over the rows that exist"
    );
    assert_eq!(x.notes.len(), 1);
    let x = split(vec![server(EndpointKind::ServiceServer, "/s", None)], 1);
    assert_eq!(
        x.for_knob(ENV_SERVICE_REQUEST),
        None,
        "an unpriced row refuses"
    );
    assert_eq!(
        x.for_knob(ENV_BUILTIN_SERVERS),
        Some(11),
        "the split still stands"
    );
    let mut x = split(vec![server(EndpointKind::ServiceServer, "/s", Some(24))], 1);
    x.keep_stated_server_total();
    assert_eq!(
        (
            x.for_knob(ENV_BUILTIN_SERVERS),
            x.for_knob(ENV_SERVICE_REQUEST)
        ),
        (None, None),
        "a stated total leaves the split underived"
    );

    // 14. phase-400 W6 — the service-client slots: an action client is three.
    let clients = |svc: Option<usize>, act: Option<usize>| {
        let mut d = image(vec![]);
        d.image
            .set_service_client_entities(svc)
            .set_action_client_entities(act);
        XrceDemand::derive(Some(&d)).for_knob(ENV_SERVICE_CLIENTS)
    };
    assert_eq!(clients(Some(1), Some(2)), Some(7));
    assert_eq!(clients(Some(0), Some(0)), Some(0), "unfloored");
    assert_eq!(clients(Some(1), None), None, "half a count is no count");

    // 15. Issue 1808 — the reply slot is the largest declared reply plus the
    //     CDR header, an action client's included; one unpriced reply keeps
    //     the default and says so; no client derives nothing.
    let client = |kind: EndpointKind, topic: &str, reply: Option<usize>| {
        let mut e = Endpoint::new(kind, "p/srv/S", topic);
        e.set_reply_bound_bytes(reply);
        e
    };
    let reply = |eps: Vec<Endpoint>| {
        let d = XrceDemand::derive(Some(&image(eps)));
        (d.for_knob(ENV_SERVICE_REPLY), d.notes.len())
    };
    assert_eq!(
        reply(vec![
            client(EndpointKind::ServiceClient, "/s", Some(300)),
            client(EndpointKind::ActionClient, "/a", Some(2000)),
        ]),
        (Some(2000 + CDR_HEADER_LEN), 0),
        "above the 1,024 default is a RAISE, not a drop"
    );
    let (v, notes) = reply(vec![
        client(EndpointKind::ServiceClient, "/s", Some(300)),
        client(EndpointKind::ServiceClient, "/t", None),
    ]);
    assert_eq!(v, None, "one unpriced reply refuses the shared size");
    assert_eq!(notes, 1, "and says so");
    assert_eq!(
        reply(vec![client(EndpointKind::ServiceServer, "/s", None)]),
        (None, 0),
        "a server receives no reply"
    );
}
