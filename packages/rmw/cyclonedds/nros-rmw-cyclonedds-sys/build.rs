//! Build script for `nros-rmw-cyclonedds-sys` (Phase 212.K.2).
//!
//! When the `vendored` feature is **off** (default), this script is a
//! no-op — the C++ backend is supplied externally (Zephyr module,
//! standalone CMake project) and we only re-export the Rust shim that
//! declares `nros_rmw_cyclonedds_register`.
//!
//! When `vendored` is **on**, we compile the existing C++ backend
//! (`packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/*.cpp`) plus a small
//! `rmw_dds_common_graph` descriptor (generated at build time via the
//! host `idlc` shipped by the sibling `cyclonedds-sys` crate) into a
//! single static library. The result is link-fed into the cargo
//! command line with `+whole-archive` so the C++ static-init
//! `nros_rmw_cyclonedds_register` (via the `vtable.cpp` register entry)
//! plus the bundled descriptor's `__attribute__((constructor))` are
//! both pulled in.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    // Phase 214.S.2 — a presence marker via `links = "cyclonedds"`: a direct
    // dependent's build script sees DEP_CYCLONEDDS_PRESENT=1. Its one
    // reader, `nros-node`'s auto-fire of the K.7.6.b
    // ~~`cyclonedds_register::register_type::<M>()`~~ hook, is gone, and
    // nothing reads the marker now.
    println!("cargo:present=1");

    // Phase 214.S.1 — vendored is now part of the default feature set
    // (was opt-in before). Existing CMake / Zephyr consumers that
    // supply the symbols externally opt out via
    // `default-features = false`.
    #[cfg(feature = "vendored")]
    vendored_build();
}

#[cfg(feature = "vendored")]
fn vendored_build() {
    use std::{env, path::PathBuf};

    // Pick up Cyclone artifacts published by `cyclonedds-sys` via the
    // `links = "ddsc"` metadata bridge. Cargo turns each `cargo:KEY=VAL`
    // emitted by the upstream into `DEP_DDSC_<KEY upper-cased>`.
    let ddsc_include = env::var_os("DEP_DDSC_INCLUDE").map(PathBuf::from).expect(
        "DEP_DDSC_INCLUDE not set — cyclonedds-sys must run first; \
         ensure the `vendored` feature pulls it in as a dependency.",
    );
    let idlc = env::var_os("DEP_DDSC_IDLC").map(PathBuf::from).expect(
        "DEP_DDSC_IDLC not set — cyclonedds-sys did not export the \
         host idlc path.",
    );
    println!("cargo:rerun-if-env-changed=DEP_DDSC_INCLUDE");
    println!("cargo:rerun-if-env-changed=DEP_DDSC_IDLC");

    let repo_root = nros_build_paths::repo_root();
    let backend_dir = repo_root.join("packages/rmw/cyclonedds/nros-rmw-cyclonedds");
    let backend_src = backend_dir.join("src");
    let backend_inc = backend_dir.join("include");
    let rmw_cffi_inc = repo_root.join("packages/core/nros-rmw-abi/include");
    // RFC-0140 D11 (phase-581 W15) — <nros/env.h>, through which every
    // environment read in the backend's sources goes. Its implementation is
    // `nros-env`, linked after this crate's archive through `nros-rmw-cffi`.
    let env_inc = repo_root.join("packages/core/nros-env/include");
    println!(
        "cargo:rerun-if-changed={}",
        env_inc.join("nros/env.h").display()
    );

    if !backend_src.is_dir() {
        panic!(
            "nros-rmw-cyclonedds-sys: backend src dir not found at {}",
            backend_src.display(),
        );
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    // -------------------------------------------------------------
    // Bake the library-internal `rmw_dds_common` discovery descriptor,
    // and (GitHub #7351) the E2E companion message type.
    //
    // These are the ONLY message types the wrapper itself bakes — each is
    // intrinsic to the RMW (`ros_discovery_info` participant matching; the
    // companion topic the runtime subscribes to whatever the image declares),
    // not a user-facing payload. Every user
    // payload type (`std_msgs/Int32`, `geometry_msgs/Twist`, …) goes
    // through the build-dep helper
    // `nros_build::cyclonedds::Descriptors` from the consumer's
    // `build.rs` (Phase 212.K.4). Never hard-code a user message type
    // here.
    // -------------------------------------------------------------
    let gen_dir = out_dir.join("cyclonedds-types");
    std::fs::create_dir_all(&gen_dir).expect("mkdir gen");
    let mut cc_c = cc::Build::new();
    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    // C only; the `cc_cpp` build below rejects both constructs by language.
    nros_cc_flags::strict_decls(&mut cc_c);
    cc_c.include(&ddsc_include)
        .include(&gen_dir)
        .flag_if_supported("-Wno-unused-parameter");

    let graph_idl = backend_src.join("idl/rmw_dds_common_graph.idl");
    println!("cargo:rerun-if-changed={}", graph_idl.display());
    bake_descriptor(
        &idlc,
        &graph_idl,
        &gen_dir,
        "rmw_dds_common_graph",
        &[(
            "rmw_dds_common::msg::dds_::ParticipantEntitiesInfo_",
            "rmw_dds_common_msg_dds__ParticipantEntitiesInfo__desc",
        )],
        &mut cc_c,
    );
    // The backend's own copy of the companion type, under its own symbol so
    // an image whose std_msgs registers the same type links both (see the
    // IDL's header).
    let companion_idl = backend_src.join("idl/std_msgs_uint8_multi_array.idl");
    println!("cargo:rerun-if-changed={}", companion_idl.display());
    cc_c.define(
        "std_msgs_msg_dds__UInt8MultiArray__desc",
        "nros_rmw_cyclonedds_companion_desc",
    );
    bake_descriptor(
        &idlc,
        &companion_idl,
        &gen_dir,
        "std_msgs_uint8_multi_array",
        &[(
            "std_msgs::msg::dds_::UInt8MultiArray_",
            "std_msgs_msg_dds__UInt8MultiArray__desc",
        )],
        &mut cc_c,
    );
    // cc::Build emits `cargo:rustc-link-lib=static=…` by default. We
    // want whole-archive for the descriptor so its
    // `__attribute__((constructor))` register TU isn't dropped.
    // Disable the default emit, compile manually, then emit our own.
    cc_c.cargo_metadata(false);
    nros_cc_flags::header_deps::track_header_deps(&mut cc_c);
    nros_cc_flags::compile_commands::compile(&mut cc_c, "nros_rmw_cyclonedds_descriptors");
    println!("cargo:rustc-link-lib=static:+whole-archive,-bundle=nros_rmw_cyclonedds_descriptors");

    // -------------------------------------------------------------
    // Compile the C++ backend.
    // -------------------------------------------------------------
    let cpp_files = [
        "vtable.cpp",
        "session.cpp",
        "publisher.cpp",
        "subscriber.cpp",
        "service.cpp",
        "descriptors.cpp",
        "graph.cpp",
        // phase-444 W3 — the graph READ slots. Added to BOTH lists in one
        // change, which is what issue 0984 is about.
        "graph_query.cpp",
        "qos.cpp",
        // issue 0984 — added by #0970 to the CMake list and NOT to this one, so
        // the cmake path linked and the cargo path did not. `check-cyclone-backend-sources`
        // now compares the two.
        "nros_sertype.cpp",
    ];
    // Phase 212.K.7.7 — bridge TUs that define the C++ entry points called
    // by the Rust `nros-rmw-cyclonedds` crate (descriptor builder + type
    // registry). The CMake target adds these too (see
    // `packages/rmw/cyclonedds/nros-rmw-cyclonedds/CMakeLists.txt:95`); without them
    // the vendored cargo build leaves the symbols undefined.
    let bridge_files = ["dynamic_type_builder.cpp"];
    let bridge_src = backend_dir.join("bridge");
    for f in cpp_files {
        println!("cargo:rerun-if-changed={}", backend_src.join(f).display());
    }
    for f in bridge_files {
        println!("cargo:rerun-if-changed={}", bridge_src.join(f).display());
    }
    let mut cc_cpp = cc::Build::new();
    cc_cpp
        .cpp(true)
        .std("c++14")
        .include(&ddsc_include)
        .include(&backend_inc)
        .include(&rmw_cffi_inc)
        .include(&env_inc)
        .include(&backend_src)
        .include(&gen_dir)
        // Mirror the project CMakeLists's hardening flags.
        .flag_if_supported("-fno-exceptions")
        .flag_if_supported("-fno-rtti")
        .flag_if_supported("-fno-threadsafe-statics")
        .flag_if_supported("-ffunction-sections")
        .flag_if_supported("-fdata-sections")
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-pedantic");
    forward_derived_knobs(&mut cc_cpp);
    // phase-548 W1 — the cargo twin of the cmake road's
    // `NROS_RMW_CYCLONEDDS_FOREIGN_WAKE=OFF` + `..._FOREIGN_WAKE_BRIDGE=ON`
    // (`nros-rmw-cyclonedds/CMakeLists.txt`): `session.cpp` then forwards a
    // data arrival through `<nros/platform_foreign_wake.h>` rather than calling
    // the runtime's wake from Cyclone's (non-kernel) receive thread, which on
    // FreeRTOS's POSIX port asserts in `vPortYield` (issue 1237).
    if env::var_os("CARGO_FEATURE_FOREIGN_WAKE_BRIDGE").is_some() {
        cc_cpp
            .define("NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE", "1")
            .define("NROS_RMW_CYCLONEDDS_FOREIGN_WAKE_BRIDGE", "1")
            .include(nros_build_paths::nros_platform_cffi_include());
    }
    for f in cpp_files {
        cc_cpp.file(backend_src.join(f));
    }
    for f in bridge_files {
        cc_cpp.file(bridge_src.join(f));
    }
    cc_cpp.cargo_metadata(false);
    nros_cc_flags::header_deps::track_header_deps(&mut cc_cpp);
    nros_cc_flags::compile_commands::compile(&mut cc_cpp, "nros_rmw_cyclonedds");
    // issue 1580 — declare every file the two compiles OPENED (the `-MMD`
    // depfiles): the backend's own headers, the RMW cffi headers and the
    // installed Cyclone headers, none of which the per-source lines name.
    // The idlc output in OUT_DIR is this script's own product and is skipped.
    nros_cc_flags::header_deps::emit_header_deps(&out_dir);
    // Force whole-archive on the C++ backend — `vtable.cpp`'s
    // `nros_rmw_cyclonedds_register` is the constructor-side entry
    // pulled in by the Rust `register()` shim. The +whole-archive
    // modifier survives Cargo propagation (unlike `cargo:rustc-link-arg`
    // which is bin-target-local).
    println!("cargo:rustc-link-lib=static:+whole-archive,-bundle=nros_rmw_cyclonedds");

    // Cyclone's wrapper drags in stdc++.
    println!("cargo:rustc-link-lib=dylib=stdc++");

    // The cmake project's `target_compile_definitions` are only relevant
    // for embedded RTOS targets — on hosted POSIX we leave them off.
}

/// phase-454 W6.c (RFC-0100 D5) — carry the model-derived CycloneDDS sizes into
/// the C++ TUs.
///
/// The Rust half of this backend reads the same numbers with `option_env!`, which
/// rustc resolves straight out of cargo's `[env]`. A C++ TU has no such reach:
/// the value has to become a `-D` on the compile line, which is what this does.
/// Both halves therefore read ONE source — the `[env]` table `nros
/// codegen-system` manages — rather than a knob each.
///
/// **Absence leaves the header default alone, deliberately.** An image nobody has
/// run `nros codegen-system` for states nothing, and every consumer keeps its own
/// default (RFC-0100 D6); `descriptors.cpp` keeps its `#ifndef ... 256`, so such
/// an image compiles byte-identically to before this wave.
///
/// `rerun-if-env-changed` and NOT a path: these are plain integers, so cargo's
/// compare-as-text is exactly right for them. Issue 0491 is about PATH variables,
/// which have three spellings for one directory; a count has one.
#[cfg(feature = "vendored")]
fn forward_derived_knobs(cc: &mut cc::Build) {
    // `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES` is the static `Entry g_entries[N]` in
    // `descriptors.cpp`. Over the cap, `register_descriptor` DROPS a type from a
    // static constructor that cannot report, and the operator meets it much later
    // as `publisher_create` returning UNSUPPORTED. The other three size the
    // descriptor builder's stack arrays; they are Rust-side today, forwarded here
    // so a C++ consumer of the same numbers reads the same table.
    //
    // `HEAP_BUDGET_BYTES` (issue 1393) is the board's `[knobs.memory]
    // heap_bytes`, which `WrittenDescriptor::cyclonedds_env` has written as a
    // cargo `[env]` row since phase-454 W6.c — and which nothing here read, so
    // `heap_budget.hpp`'s `kHeapBudgetStated` was false on every cargo build and
    // RFC-0100 D11's boot assertion in `session.cpp` was inert on that road. It
    // is a FLOOR check and silent when unstated, so forwarding it can only make
    // an image that states a budget below its own certain need say so at boot.
    const KNOBS: &[&str] = &[
        "NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES",
        "NROS_CYCLONEDDS_MAX_FIELDS",
        "NROS_CYCLONEDDS_MAX_KINDS",
        "NROS_CYCLONEDDS_MAX_NESTED_DEPTH",
        "NROS_CYCLONEDDS_HEAP_BUDGET_BYTES",
    ];
    //
    // phase-484 W5a — read through the one ladder, which watches and reads every
    // registry spelling of each knob. `strict_env`: a non-numeric value is a hard
    // failure rather than a silent skip — the producer (`nros codegen-system`)
    // emits digits, so anything else is a hand-edit, and compiling with the
    // DEFAULT while the user believes they set a size is the exact silent-default
    // shape this campaign removes. `stated()`, not `resolve()`: absence must
    // leave the header default alone (above).
    for knob in KNOBS {
        if let Some(value) = nros_zephyr_build::knob(knob).strict_env().stated() {
            cc.define(knob, value.to_string().as_str());
        }
    }
}

/// Drive `idlc -t -l c` over `idl_path`, emit a tiny register TU per
/// `(type_name, descriptor_symbol)` pair (one constructor each), and
/// add both to `cc`. Matches the cmake helper
/// `nros_rmw_cyclonedds_idlc_compile()` in
/// `packages/rmw/cyclonedds/nros-rmw-cyclonedds/cmake/NrosRmwCycloneddsTypeSupport.cmake`.
#[cfg(feature = "vendored")]
fn bake_descriptor(
    idlc: &std::path::Path,
    idl_path: &std::path::Path,
    gen_dir: &std::path::Path,
    stem: &str,
    types: &[(&str, &str)],
    cc: &mut cc::Build,
) {
    use std::process::Command;
    let status = Command::new(idlc)
        .args(["-t", "-l", "c", "-o"])
        .arg(gen_dir)
        .arg(idl_path)
        .status()
        .expect("invoke idlc");
    if !status.success() {
        panic!("idlc failed on {}", idl_path.display());
    }
    let gen_c = gen_dir.join(format!("{stem}.c"));
    let gen_h = gen_dir.join(format!("{stem}.h"));
    if !gen_c.is_file() || !gen_h.is_file() {
        panic!(
            "idlc did not emit expected outputs at {} / {}",
            gen_c.display(),
            gen_h.display(),
        );
    }
    cc.file(&gen_c);
    for (idx, (type_name, desc_sym)) in types.iter().enumerate() {
        let reg = gen_dir.join(format!("{stem}_register_{idx}.c"));
        let src = format!(
            r#"/* Auto-generated by nros-rmw-cyclonedds-sys build.rs */
#include "dds/dds.h"
#include "{stem}.h"

extern const dds_topic_descriptor_t {desc_sym};

void nros_rmw_cyclonedds_register_descriptor(
    const char *type_name, const dds_topic_descriptor_t *desc);

void register_{stem}_{idx}(void) {{
    nros_rmw_cyclonedds_register_descriptor(
        "{type_name}", &{desc_sym});
}}

__attribute__((constructor))
static void register_{stem}_{idx}_constructor(void) {{
    register_{stem}_{idx}();
}}
"#,
        );
        std::fs::write(&reg, src).expect("write register TU");
        cc.file(&reg);
    }
}
