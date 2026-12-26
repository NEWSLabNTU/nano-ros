//! Build-script helper for extracting Rust-side type sizes from a compiled rlib.
//!
//! The sibling `nros` crate exports sizes of its internal handle types via
//! `export_size!`, which emits `#[used] static __NROS_SIZE_FOO: [u8; size_of::<Foo>()]`.
//! This crate provides two helpers that consumer build scripts (`nros-c/build.rs`,
//! `nros-cpp/build.rs`) can call to recover those sizes at build time:
//!
//! * [`find_dep_rlib`] — locate the rlib for a direct dependency by spawning
//!   a nested `cargo build --message-format=json` and parsing the artifact event.
//! * [`extract_sizes`] — parse an rlib as an `ar` archive and, for every defined
//!   symbol whose name begins with a given prefix, record its storage size.
//!
//! See [Phase 87](../../../../docs/roadmap/phase-87-nros-cpp-compile-time-sizes.md)
//! for the motivating design; [Phase 118.E](../../../../docs/roadmap/phase-118-E-size-probe-rigorization.md)
//! for the race-hardening rewrite.
//!
//! # Probe mechanism
//!
//! Two layered paths. The first that succeeds wins.
//!
//! 1. **Isolated nested cargo (primary).** Spawns `cargo build -p <crate>
//!    --target=<triple> --no-default-features --features=<resolved>
//!    --message-format=json` against a probe-only target dir
//!    (`$OUT_DIR/sizes-probe-target-<rustc-slug>/` by default; override
//!    via `NROS_SIZES_PROBE_TARGET_DIR`). The probe-only target dir
//!    sidesteps the outer cargo's exclusive flock on its target dir —
//!    same-dir nested invocations deadlock because cargo holds the lock
//!    for the entire outer build, including time waiting on build-script
//!    subprocesses. The `compiler-artifact` JSON event reports the
//!    canonical rlib path deterministically on completion. Cost: one
//!    duplicate compile of the probed crate per (target, features) on a
//!    cold probe cache; warm-cache reruns are sub-second.
//!
//! There is deliberately NO fallback. A filesystem-watch path used to poll
//! `<target>/<triple>/<profile>/deps/` for an rlib the outer build might
//! produce, and it was removed by issue 0464 (completing phase-118.E.6, which
//! had planned exactly this and deferred it). Two reasons, and the second is
//! the serious one:
//!
//! * It was a RACE. Whether the rlib appeared before a 60 s timeout depended on
//!   the outer cargo's scheduling, so the build was not deterministic.
//! * It selected the NEWEST matching rlib by mtime, which in a shared probe
//!   directory could be ANOTHER consumer's build — observed resolving
//!   `EXECUTOR_SIZE` to 88680 in one crate and 89392 in another within one
//!   workspace.
//!
//! These sizes become the opaque-storage macros C and C++ callers allocate
//! against, so an approximate answer is a short buffer rather than a wrong
//! report. The probe now either computes the size or fails the build.
//!
//! # Corrosion / cross-toolchain compatibility
//!
//! Cross-build env (corrosion-driven CMake, etc.) leaks target-side
//! `RUSTFLAGS` into every rustc invocation, which breaks host-side
//! proc-macro compiles inside the nested cargo. The probe strips
//! `RUSTFLAGS`, `CARGO_BUILD_RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`,
//! `CARGO_BUILD_TARGET`, and `CARGO_BUILD_TARGET_DIR` from the nested
//! env. Safe because:
//!
//! * Rlibs don't link → link-args don't apply.
//! * `size_of::<T>()` depends on the target *triple*'s data layout, not on
//!   `-C target-cpu` / `-C target-feature` (those affect codegen, not layout).
//!
//! `--no-default-features` is mandatory on the nested invocation: most
//! nros crates default to `std`, which would auto-link on bare-metal
//! targets and fail. The explicit `--features` arg below restores
//! whatever the consumer activated (including `std` when target=host).
//!
//! When even the env scrubbing isn't enough (e.g. custom-target JSON
//! specs that don't resolve in the nested invocation), the filesystem
//! fallback takes over.

use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    process::Command,
};

use object::{File as ObjectFile, Object, ObjectSymbol, read::archive::ArchiveFile};

// Issue 2840 -- the orchestration's `NROS_*` names, HARVESTED by
// `scripts/gen-probe-orchestration-knobs.py`: assigned by a workflow, script or
// justfile, and read by no source that reaches a probed compile.
mod orchestration_knobs;
use orchestration_knobs::ORCHESTRATION_KNOBS;

/// Errors returned by this crate's helpers.
#[derive(Debug)]
pub enum Error {
    /// `cargo metadata` could not be invoked or returned a non-zero exit status.
    CargoMetadata(String),
    /// The metadata JSON was missing an expected field or had the wrong shape.
    MalformedMetadata(&'static str),
    /// No rlib matching `lib<name>-*.rlib` was found in any candidate `deps/` directory.
    RlibNotFound {
        crate_name: String,
        searched: Vec<PathBuf>,
    },
    /// I/O error reading a file from disk.
    Io(std::io::Error),
    /// The `object` crate could not parse the rlib or one of its members.
    Object(object::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::CargoMetadata(msg) => write!(f, "cargo metadata failed: {msg}"),
            Error::MalformedMetadata(field) => {
                write!(f, "cargo metadata missing or malformed field: {field}")
            }
            Error::RlibNotFound {
                crate_name,
                searched,
            } => {
                write!(
                    f,
                    "no rlib matching lib{crate_name}-*.rlib found; searched: {searched:?}"
                )
            }
            Error::Io(e) => write!(f, "io error: {e}"),
            Error::Object(e) => write!(f, "object parse error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<object::Error> for Error {
    fn from(e: object::Error) -> Self {
        Error::Object(e)
    }
}

/// Issue 0563 — make the CONSUMING build script re-run when the crate this
/// probe measured changes.
///
/// The probe answers "how big is `Executor` on this target", and its consumers
/// bake that number into a generated header (`EXECUTOR_OPAQUE_U64S`). But a
/// build script is re-run only when its OWN package changes, never when a
/// dependency does — so editing `nros-node`'s layout left the number stale,
/// while `nros-c` itself recompiled against the new layout. The two then
/// disagreed and the const assert fired:
///
/// ```text
/// error[E0080]: evaluation panicked: EXECUTOR_OPAQUE_U64S too small for
/// Executor + backing
/// ```
///
/// which names neither the real cause nor a working remedy — the suggested
/// knobs are unrelated, and only `touch`ing the consumer's `build.rs` cleared
/// it. That is the issue-0196 shape (a probe watching less than it consumes)
/// and the same family as the sizes-header mirror bugs 0088/0114/0122/0123/
/// 0245/0268.
///
/// The watch list is rustc's own depfile for the probe rlib, so it is exact and
/// carries no hardcoded paths: every source that went into the measurement is
/// watched, and nothing else.
/// Locate rustc's depfile for a probe rlib. Issue 0563 / phase-400 W5.
///
/// Cargo writes the depfile beside the UPLIFTED artifact
/// (`<profile>/libnros.rlib` + `<profile>/libnros.d`) and NOT beside the hashed
/// copy in `deps/`. Measured in this repo's shared probe store: 182 uplifted
/// rlibs, 182 depfiles, and 269 `deps/` rlibs with none.
///
/// `filenames` in cargo's `compiler-artifact` event can name either, so a lookup
/// that only tried `rlib.with_extension("d")` found nothing whenever it got the
/// `deps/` spelling — which is why the caller's watch list was empty in some
/// builds and complete in others, for the same crate, minutes apart.
fn probe_depfile(rlib: &Path) -> Option<PathBuf> {
    let beside = rlib.with_extension("d");
    if beside.is_file() {
        return Some(beside);
    }
    // `deps/libnros-<hash>.rlib` -> `../libnros.d`. The hash suffix is what
    // distinguishes the unit; the depfile is named for the CRATE.
    let parent = rlib.parent()?;
    if parent.file_name()? != "deps" {
        return None;
    }
    let stem = rlib.file_stem()?.to_str()?;
    let (name, _hash) = stem.rsplit_once('-')?;
    let uplifted = parent.parent()?.join(format!("{name}.d"));
    uplifted.is_file().then_some(uplifted)
}

fn emit_probe_watches(rlib: &Path) {
    let dep = probe_depfile(rlib).unwrap_or_else(|| {
        // NOT a silent return. This used to be `let Ok(..) = read else { return }`,
        // which emitted ZERO watches whenever the depfile was not where it looked
        // — see `probe_depfile` for why that was most of the time — and left the
        // consumer's build script watching nothing of the crate it measured.
        //
        // That is the exact defect issue 0563 filed and this function was written
        // to fix, reintroduced by its own error handling, and it is silent in the
        // direction that ships: the stale size surfaces later as
        // `EXECUTOR_OPAQUE_U64S too small` in a different crate.
        //
        // phase-400 W5 measured what it costs once probe dirs are SHARED: cargo
        // decides freshness from the RECORDED path list, so one build that
        // recorded no watches governs every consumer keyed the same way. Observed
        // as 132 paths in nine Zephyr trees and 21 in a tenth
        // (`just shared-dir-churn`).
        //
        // So the contract in the doc comment above — "every source that went into
        // the measurement is watched" — is enforced rather than described. If it
        // cannot be met, the build stops here, where the message can name the
        // cause, instead of two crates away where it cannot.
        panic!(
            // issue 0563.
            "nros-sizes-build: no depfile for probe rlib {}\n\
             Looked beside it and, for a `deps/` artifact, at the uplifted \
             sibling one directory up.\n\
             Without it this probe cannot state what it measured, and the \
             consumer would silently stop rebuilding when that crate changes \
.",
            rlib.display()
        )
    });
    let Ok(text) = std::fs::read_to_string(&dep) else {
        panic!(
            "nros-sizes-build: cannot read probe depfile {}",
            dep.display()
        )
    };
    // `<target>: <src> <src> …`. Only the first colon separates; Windows drive
    // letters are not a concern here and paths in this tree contain no spaces.
    let Some((_, rest)) = text.split_once(':') else {
        return;
    };
    // Anything under the probe's own target dir is a build artifact (OUT_DIR
    // `*_config.rs` and friends). Watching those would arm a rebuild on output
    // this very probe produces, so they are skipped — sources only.
    let probe_root = rlib.ancestors().find(|p| p.ends_with("sizes-probe"));
    for f in rest.split_whitespace() {
        let path = Path::new(f);
        if let Some(root) = probe_root
            && path.starts_with(root)
        {
            continue;
        }
        println!("cargo:rerun-if-changed={f}");
    }
}

/// Locate the rlib for `crate_name` containing Phase 87's size-probe
/// symbols (any defined symbol starting with `symbol_prefix`).
///
/// Builds `crate_name` in an isolated nested target dir and returns the
/// resulting rlib. There is no fallback: on failure the caller must fail the
/// build rather than guess a size (issue 0464).
pub fn find_dep_rlib(crate_name: &str, symbol_prefix: &str) -> Result<PathBuf, Error> {
    find_dep_rlib_isolated(crate_name, symbol_prefix, &[], |_| ()).map(|(p, ())| p)
}

/// The variable the nested probe cargo carries, and no other build does.
///
/// Issue 1765 — `nros`'s `build.rs` refuses `ffi-size-markers` unless it is
/// set, so the markers can exist in the probe's own rlib and nowhere that is
/// linked. Its other spelling is `PROBE_BUILD_ENV` in `nros/build.rs`.
pub const PROBE_BUILD_ENV: &str = "NROS_SIZES_PROBE_BUILD";

/// [`find_dep_rlib`], plus features that ONLY the probe's build turns on.
///
/// Issue 1765 — the size markers are such a feature. They used to be enabled
/// on the consumer's own dependency so that forwarding (issue 0665) carried
/// them into the probe, which also put them in the consumer's LINKED staticlib:
/// zero-filled flash the size of every probed type. Naming them here instead
/// adds them to the nested build alone. They join the probe-dir key like any
/// other feature, so a probe dir never mixes a marked and an unmarked rlib.
pub fn find_dep_rlib_with_probe_features(
    crate_name: &str,
    symbol_prefix: &str,
    probe_features: &[&str],
) -> Result<PathBuf, Error> {
    find_dep_rlib_isolated(crate_name, symbol_prefix, probe_features, |_| ()).map(|(p, ())| p)
}

/// [`find_dep_rlib_with_probe_features`], and the `symbol_prefix` sizes read
/// from the rlib it found, BOTH under the probe directory's lock.
///
/// #7634 -- the probe directory is shared by every consumer with the same key,
/// and each nested build that is not fresh re-links the uplifted
/// `<profile>/lib<crate>.rlib` (cargo removes it, then hard-links it again).
/// Reading that path after the lock was released raced a concurrent prober:
/// `extract_sizes` met `ENOENT` in the window between remove and link, which
/// stopped a parallel `ci gate`. Locate and read now happen in one critical
/// section, so no prober of this directory relinks the rlib in between.
///
/// The outer `Result` is the locate; the inner one is the read.
pub fn probe_sizes_with_probe_features(
    crate_name: &str,
    symbol_prefix: &str,
    probe_features: &[&str],
) -> Result<ProbedSizes, Error> {
    find_dep_rlib_isolated(crate_name, symbol_prefix, probe_features, |rlib| {
        extract_sizes(rlib, symbol_prefix)
    })
}

/// What [`probe_sizes_with_probe_features`] found: the rlib, and the sizes
/// read from it (or why they could not be read).
pub type ProbedSizes = (PathBuf, Result<HashMap<String, u64>, Error>);

/// #7634 -- an exclusive advisory lock on one probe directory, held from
/// before its nested cargo runs until the caller has read what it built.
/// Every prober of the directory goes through [`find_dep_rlib_isolated`], so
/// all of them take it. Cargo's own lock on the target dir covers only the
/// build; this one also covers the read after it. Released when dropped (the
/// descriptor closes). Without a usable lockfile it degrades to no lock,
/// which is the behaviour before #7634, rather than failing the build.
struct ProbeDirLock {
    #[cfg(unix)]
    _file: Option<std::fs::File>,
}

impl ProbeDirLock {
    /// The lockfile's name inside the probe directory.
    const NAME: &'static str = ".nros-probe.lock";

    fn acquire(dir: &Path) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let _ = std::fs::create_dir_all(dir);
            let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(dir.join(Self::NAME))
            else {
                return ProbeDirLock { _file: None };
            };
            // Declared inline: this crate is in every C/C++ build script's
            // graph and carries no `libc` dependency (as nros-build-helpers'
            // header lock does).
            unsafe extern "C" {
                fn flock(fd: i32, op: i32) -> i32;
            }
            const LOCK_EX: i32 = 2;
            const EINTR: i32 = 4;
            loop {
                // SAFETY: `file` is open for the whole call, and flock reads
                // only the descriptor.
                if unsafe { flock(file.as_raw_fd(), LOCK_EX) } == 0 {
                    return ProbeDirLock { _file: Some(file) };
                }
                if std::io::Error::last_os_error().raw_os_error() != Some(EINTR) {
                    return ProbeDirLock { _file: None };
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            ProbeDirLock {}
        }
    }
}

/// The probe's feature list: what the caller forwards plus the probe-only
/// features, sorted and de-duplicated so order can never split a probe key.
fn with_probe_features(mut forwarded: Vec<String>, probe_features: &[&str]) -> Vec<String> {
    forwarded.extend(probe_features.iter().map(|f| (*f).to_string()));
    // Issue 2840 -- a feature MEASURED not to change any probed size neither
    // keys the probe nor reaches its nested build, so its twins share one.
    forwarded.retain(|f| !is_size_neutral_feature(f));
    forwarded.sort();
    forwarded.dedup();
    forwarded
}

/// Issue 2840 -- probed-crate features that change no `__NROS_SIZE_*` answer.
///
/// Not an argument, a MEASUREMENT: `just check probe-size-neutral-features`
/// builds the probed crate with and without each one, over every feature set
/// the tier-1 probe tree held a twin of and over a 32-bit target, and fails
/// when any marker differs. A feature that starts changing a size turns that
/// gate red instead of handing one image another's sizes (issue 0528).
///
/// `profile-mode` (nros-node's host profiler, which also turns on
/// `nros-rmw/sync-spin`): on host 142's tier-1 run of 2026-11-25, 89 probe
/// keys carried it, each with a plain twin whose 18 size markers were
/// identical: 15.3 GiB of the 34.6 GiB probe tree.
pub const SIZE_NEUTRAL_FEATURES: &[(&str, &str)] = &[(
    "profile-mode",
    // Issue 2840.
    "89 of 89 tier-1 twins measured identical",
)];

fn is_size_neutral_feature(f: &str) -> bool {
    SIZE_NEUTRAL_FEATURES.iter().any(|(n, _)| *n == f)
}

fn find_dep_rlib_isolated<T>(
    crate_name: &str,
    symbol_prefix: &str,
    probe_features: &[&str],
    then: impl FnOnce(&Path) -> T,
) -> Result<(PathBuf, T), Error> {
    let target = env::var("TARGET").map_err(|_| Error::MalformedMetadata("TARGET"))?;
    // phase-336 — the probe must compile at the SAME profile as the outer
    // build. `PROFILE` only ever says `debug` or `release` (cargo reports the
    // INHERITED base for a custom profile), so a `nros-relwithdebinfo` outer
    // build made this probe run a full extra `--release` compile of the crate
    // under test. `profile_dir_name()` recovers the real one from `OUT_DIR`.
    let profile = profile_dir_name()
        .or_else(|| env::var("PROFILE").ok())
        .unwrap_or_else(|| "debug".to_string());

    // Phase 118.E.2 (rustc isolation): include a slug derived from
    // `rustc -V` in the probe target dir name. Without it, switching
    // toolchains (e.g. rustup nightly → stable, or a corrosion build
    // that overrides CARGO_BUILD_RUSTC) leaves rmeta files in the
    // probe dir compiled by the previous rustc; the next cargo run
    // explodes with E0514 "found crate `X` compiled by an incompatible
    // version of rustc" instead of recompiling from scratch.
    // The rustc slug is appended in BOTH branches. It is what keeps a probe dir
    // from mixing rmeta produced by different toolchains — switch rustup
    // channels, or let corrosion override `CARGO_BUILD_RUSTC`, and the next
    // nested cargo dies with E0514 ("compiled by an incompatible version of
    // rustc") instead of recompiling.
    //
    // phase-336 W7: the env branch used the caller's path VERBATIM, so a
    // SHARED probe dir — the whole point of the env knob — silently gave up
    // that isolation. Sharing is only safe because the slug is here.
    let rustc_slug = rustc_version_slug();
    // Resolve the feature set BEFORE choosing the dir — it is part of the key.
    // (The nested `--features` argument below uses the same value.)
    let forwarded = resolved_features_for(crate_name).unwrap_or_else(|e| {
        println!(
            "cargo:warning=nros-sizes-build: feature-set resolution \
             failed ({e}); falling back to identity forwarding"
        );
        forwarded_features()
    });
    let forwarded = with_probe_features(forwarded, probe_features);
    let probe_target_dir = if let Ok(dir) = env::var("NROS_SIZES_PROBE_TARGET_DIR") {
        // A SHARED dir must be keyed by everything that changes the probe's
        // ANSWER, not just by the toolchain.
        //
        // phase-336 W7 keyed it by the rustc slug alone. Nine differently-
        // featured `nros` rlibs then piled into one directory, and the
        // filesystem fallback — which picks the NEWEST rlib by mtime — could
        // return another consumer's build. That is not theoretical: it made
        // nros-c and nros-cpp resolve different `EXECUTOR_SIZE` values (88680
        // vs 89392) in the same workspace, tripping the header-agreement guard
        // and failing every C++ workspace fixture build.
        //
        // Keying by (target, features) restores the isolation while keeping the
        // reuse: consumers that would produce the SAME artifact still share.
        let key = probe_key(&target, &forwarded);
        PathBuf::from(dir).join(&rustc_slug).join(key)
    } else if let Some(build_root) =
        nros_build_paths::try_repo_root().and_then(|r| nros_build_paths::shared_build_root(&r))
    {
        // phase-343 I1 — the SHARED dir is now the DEFAULT, not an opt-in.
        //
        // It used to be reachable only by exporting NROS_SIZES_PROBE_TARGET_DIR,
        // which `scripts/build/cargo.sh` does — so anything not transiting that
        // script (a bare `cargo build` in a leaf, a nested cmake/corrosion
        // probe, an IDE) silently took the branch below and paid ~195 MiB for a
        // private copy. Measured: 425 leaked probe dirs, 63.1 GiB, deduplicating
        // 81:1. Both branches were live in the same tree in the same week and
        // the wasteful one was the default, with no diagnostic.
        //
        // Keyed IDENTICALLY to the env branch — (rustc slug, target, features).
        // That keying is not cosmetic: phase-336 W7 keyed by rustc slug alone,
        // nine differently-featured `nros` rlibs piled into one directory, and
        // the mtime-newest fallback returned another consumer's build (nros-c
        // and nros-cpp resolved EXECUTOR_SIZE 88680 vs 89392). Sharing without
        // this key is worse than not sharing.
        //
        // Issue 2445: the root is `shared_build_root`, the rule the metadata
        // and Corrosion probes ask, so `NROS_BUILD_ROOT` moves this one too and
        // an installed SDK root is never written into (the branch below runs).
        let key = probe_key(&target, &forwarded);
        build_root.join("sizes-probe").join(&rustc_slug).join(key)
    } else {
        // Out-of-tree consumer with no nano-ros checkout to find, or an
        // installed SDK root (issue 2445): keep the private dir. Correctness first — there is no shared root to share.
        let out_dir = env::var("OUT_DIR").map_err(|_| Error::MalformedMetadata("OUT_DIR"))?;
        PathBuf::from(out_dir).join(format!("sizes-probe-target-{rustc_slug}"))
    };

    // phase-353 W4 — record WHY this directory exists.
    //
    // The key is an opaque FNV hash, so a probe dir carries no evidence of what
    // produced it. Measured 2026-08-15: 110 sub-key directories under one rustc
    // key holding 18 distinct `nros-core` identities, 37 GB — and there was no
    // way to tell whether they were split by target, by features or by knobs
    // without re-deriving every consumer's build. A key that cannot be
    // attributed cannot be narrowed, so narrowing it starts here.
    //
    // Write-once (`create_new`): identical for a given key by construction, and
    // never rewritten, so concurrent probes racing on the same directory cannot
    // expose a partial read and no mtime is restamped (issue 0562).
    //
    // Diagnostic only — nothing reads this back. It must never become an input
    // to the key it describes.
    if let Err(e) = write_key_provenance(&probe_target_dir, &target, &forwarded) {
        // A probe that cannot write its own note is not a probe that should
        // fail; the sizes are what matter.
        println!("cargo:warning=nros-sizes-build: could not record probe key inputs: {e}");
    }

    // #7634 -- held until `then` has read the rlib (see `ProbeDirLock`).
    let _lock = ProbeDirLock::acquire(&probe_target_dir);
    let mut cmd = nested_cargo();
    cmd.env("CARGO_TARGET_DIR", &probe_target_dir)
        // issue 1765 — marks this build as the probe, the one place a
        // probe-only feature (the size markers) is allowed to compile.
        .env(PROBE_BUILD_ENV, "1")
        .arg("build")
        // Lock discipline (issue 1307's rule). Since phase-561 the probe
        // injects no `[patch]`, so it resolves exactly the workspace lock the
        // outer build already resolved: `--locked` holds, and a mismatch is
        // an error instead of a silent rewrite of a tracked file.
        .arg("--locked")
        .arg("-p")
        .arg(crate_name)
        .arg("--target")
        .arg(&target)
        // Phase 118.E.2: must disable default features so the nested
        // invocation matches the outer's intent. Most nros crates
        // default to `std`; on bare-metal targets (`thumbv7m-none-eabi`
        // etc.) auto-enabling `std` makes `nros-serdes` and friends
        // emit `extern crate std` and fail with E0463 "can't find crate
        // for `std`". The explicit `--features` arg below restores
        // whatever the consumer actually activated (including `std`
        // when target=host).
        .arg("--no-default-features")
        .arg("--message-format=json-render-diagnostics");
    // Flags from the shared table, keyed by the target-directory name we
    // recovered above (see `nros_cargo_profile::build_args_for_dir`).
    for flag in nros_cargo_profile::build_args_for_dir(&profile) {
        cmd.arg(flag);
    }
    // Issue 2064 — the probe reads `size_of` results, which no LTO setting
    // changes, so its own build turns LTO OFF. Under a fat-LTO profile
    // (`nros-minsizerel`: every NuttX image and the C++ FFI glue) rustc emits
    // the rlib's members as LLVM bitcode, which the `object` path cannot read;
    // the only reader left is rustc's `llvm-nm` from the `llvm-tools`
    // component. A contributor host usually has it, an installed SDK user does
    // not, so the same image probed fine from a checkout and returned NO sizes
    // from an installed SDK. The outer image keeps its LTO; only this isolated
    // build changes, and a `--config` outranks the `CARGO_PROFILE_*` env that
    // defines the preset.
    cmd.arg("--config").arg(probe_lto_off_config(&profile));
    // Issue #6178 -- the probe reads sizes, and no debuginfo setting changes a
    // size, so its own build emits none. Tier 1 builds ~110 probes (one per
    // key) and each carried a full debug build's debuginfo, host build scripts
    // and proc-macros included: ~19.5 GiB peak on runner 118. Incremental
    // state is likewise only a probe's cost: a probe dir is built once per key.
    for flag in probe_lean_configs(&profile) {
        cmd.arg("--config").arg(flag);
    }

    // NuttX build-std targets (`*-nuttx-*`) have NO precompiled `std`/`core`
    // shipped with the toolchain, so — unlike host or the tier-2 embedded
    // triples (zephyr `thumbv*`, riscv32, esp32, baremetal, threadx, all of
    // which ship a precompiled `core`/`std`) — the nested probe must compile
    // the standard library from source, exactly as the board FFI crate's
    // outer build does. Without this the nested cargo fails
    // `error[E0463]: can't find crate for core`, the probe falls back to the
    // filesystem watch (which loses a timing race against the slow
    // std-from-source compile), and the consumer dropped to the committed
    // ~~`NUTTX_FALLBACK_SIZES`~~ — which silently rots below the real
    // `size_of::<Executor>()` and trips the `EXECUTOR_OPAQUE_U64S too small`
    // const assertion.
    //
    // Mirror the board's cargo settings: `build-std = ["core", "alloc",
    // "panic_abort"]` with `compiler-builtins-mem`.
    //
    // The nightly toolchain is inherited from the outer NuttX build (its
    // `rust-toolchain.toml` pins the nightly that `-Z build-std` requires);
    // `ffi-size-markers` (which emits the probed `__NROS_SIZE_*` symbols) is
    // supplied by workspace feature unification, same as on the host probe.
    // STRICTLY gated on a NuttX triple: host + every precompiled-std target is
    // untouched, and on a non-nightly toolchain the `-Z` flags just fail the
    // nested build → the existing filesystem fallback runs (no worse than
    // before).
    if target.contains("nuttx") {
        // phase-561 W2 — `core`/`alloc`, as the board's own cargo settings: no
        // NuttX image compiles `std`, so neither does its probe, and no
        // `libc` patch is needed (crates.io `libc` serves the host side).
        cmd.arg("-Z").arg("build-std=core,alloc,panic_abort");
        cmd.arg("-Z")
            .arg("build-std-features=compiler-builtins-mem");
    }

    // Phase 118.E.2 (corrosion compat): scrub env vars that the outer
    // cross-build (typically corrosion-driven CMake) injects globally
    // and which break the nested cargo's host-side proc-macro compiles.
    // `RUSTFLAGS` applies to every rustc invocation under cargo,
    // including host crates like `proc-macro2`; cross-target link-args
    // (`-C link-arg=...`, `-C linker=...`) make those fail. Stripping
    // them is safe for size-probing because:
    //   * rlibs don't link, so link-args don't matter;
    //   * `size_of::<T>()` depends on the target *triple*'s data
    //     layout, not on `-C target-cpu` / `-C target-feature` (those
    //     control codegen, not layout).
    // We keep `CARGO_TARGET_<TRIPLE>_RUSTFLAGS` because it's already
    // target-scoped and won't poison host builds.
    // ISSUE 0022 — strip the make jobserver from the nested probe cargo. This is
    // the SOURCE fix for the cyclone fixture deadlock (every platform's cyclone
    // build goes through `nros`, hence this probe). When the outer build runs
    // under a GNU make jobserver (the fixture builder uses `make
    // --jobserver-style=fifo`), the outer cargo holds jobserver tokens and then
    // BLOCKS in this build script waiting for the nested probe cargo below; if
    // the probe inherited the same jobserver it would wait for a token the outer
    // cargo holds → circular wait (cargo does not release its tokens before
    // blocking on a child cargo — a known recursive-cargo jobserver hazard).
    // Removing `MAKEFLAGS` / `CARGO_MAKEFLAGS` makes the probe use its OWN job
    // budget, so it never competes for the parent's tokens and the deadlock
    // cannot form — on ANY platform, without disabling jobserver coordination
    // for the outer build. DO NOT drop these two without restoring an
    // equivalent jobserver strip (see the issue-0022 box in
    // scripts/build/fixture-make-driver.sh).
    for var in NESTED_CARGO_ENV_STRIP {
        cmd.env_remove(var);
    }

    // Issue 2962 -- on a target with no atomic CAS (thumbv6m: rpi-pico-w-zephyr),
    // `nros` alone does not compile: its graph uses portable-atomic's RMW
    // atomics, and no library in it chooses portable-atomic's backend any more
    // (the image root does: the `zephyr` crate, or `nros-c`'s
    // `critical-section`). This nested build IS a library graph alone, so it
    // chooses one itself, the one that needs no impl: the single-core cfg. Only
    // the layout is read from the rlib, and a type's size does not depend on
    // how its atomics are implemented. Asked of the build script's own target
    // (`CARGO_CFG_TARGET_HAS_ATOMIC`), so a host or CAS-capable build is
    // untouched.
    if let Some(flags) = no_cas_probe_rustflags(
        &target,
        std::env::var_os("CARGO_CFG_TARGET_ARCH").is_some(),
        std::env::var("CARGO_CFG_TARGET_HAS_ATOMIC").ok().as_deref(),
    ) {
        cmd.arg("--config").arg(flags);
    }

    // Phase 118.E.2: derive the feature set for the nested invocation
    // by intersecting the consumer's active features (CARGO_FEATURE_*
    // env vars) with the probed crate's declared features (queried via
    // `cargo metadata --no-deps`). This filter is necessary because
    // consumer crates may carry features the probed crate doesn't
    // (e.g. `unstable-zenoh-api` is exposed by nros-cpp but not by
    // nros), and `cargo build --features <unknown>` errors out.
    // `forwarded` was resolved above — it keys the probe dir as well.
    if !forwarded.is_empty() {
        cmd.arg("--features").arg(forwarded.join(","));
    }

    // Backstop, not the mechanism: the flags above are version-dependent, and
    // a silently-ignored redirect is exactly how this class regresses. Snapshot
    // the workspace lock and restore it if the nested build moved it.
    let lock_guard = WorkspaceLockGuard::snapshot();

    let output = cmd
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    lock_guard.restore_if_moved();
    if !output.status.success() {
        // Write full stderr to a debug log next to the probe target dir
        // so the user can inspect the actual rustc error message; the
        // `cargo:warning=` carries only a path pointer + short summary.
        let log_path = probe_target_dir.join("nested-cargo-stderr.log");
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&log_path, &output.stderr);

        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr
            .lines()
            .filter(|l| l.starts_with("error") || l.starts_with("  --> ") || l.starts_with("note:"))
            .take(6)
            .collect::<Vec<_>>()
            .join(" | ");
        // Issue 1898 — a cargo error's WHY is the last block of its `Caused by:`
        // chain, which is indented and so matched by none of the prefixes above.
        let last = match nros_cargo_profile::diagnostic::root_cause(&stderr) {
            Some(cause) => format!("{last} | root cause: {cause}"),
            None => last,
        };
        return Err(Error::CargoMetadata(format!(
            "nested cargo build failed (full log: {}): {}",
            log_path.display(),
            if last.is_empty() {
                "(no error-prefixed lines captured)"
            } else {
                &last
            }
        )));
    }

    for line in output.stdout.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if json.get("reason").and_then(|r| r.as_str()) != Some("compiler-artifact") {
            continue;
        }
        let Some(target_obj) = json.get("target") else {
            continue;
        };
        if target_obj.get("name").and_then(|n| n.as_str()) != Some(crate_name) {
            continue;
        }
        let Some(filenames) = json.get("filenames").and_then(|f| f.as_array()) else {
            continue;
        };
        for fname in filenames {
            let Some(s) = fname.as_str() else { continue };
            if s.ends_with(".rlib") {
                let path = PathBuf::from(s);
                // Validate symbols are present before returning. If the
                // rlib was compiled without RMW features (e.g. workspace
                // default `cargo check`), the probe symbols won't exist
                // and the consumer should fall through to its
                // `unwrap_or(0)` path.
                if let Ok(sizes) = extract_sizes(&path, symbol_prefix)
                    && !sizes.is_empty()
                {
                    emit_probe_watches(&path);
                    let read = then(&path);
                    return Ok((path, read));
                }
                // Symbol-less rlib — still return the path so callers
                // can emit a warning and fall back.
                emit_probe_watches(&path);
                let read = then(&path);
                return Ok((path, read));
            }
        }
    }

    Err(Error::RlibNotFound {
        crate_name: crate_name.to_string(),
        searched: vec![probe_target_dir],
    })
}

// ---------------------------------------------------------------------------
// Lock discipline for the nested probe cargo (issue 1307)
// ---------------------------------------------------------------------------

/// Write-then-rename, so no reader ever sees a half-written lockfile.
///
/// The temp name is a dotfile in the same directory (rename must not cross
/// filesystems) and carries the pid, so concurrent writers do not share it.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Cargo.lock".to_string());
    let tmp = path.with_file_name(format!(".{name}.nros-tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Issue 2962 -- the `--config` that gives the nested probe a portable-atomic
/// backend on a target without atomic CAS, or None when the target has CAS or
/// this is not a build script (`in_build_script`: cargo set the target's
/// `CARGO_CFG_*`). `has_atomic` is cargo's `CARGO_CFG_TARGET_HAS_ATOMIC`
/// (`"8,16,32,64,ptr"` on a CAS target); cargo leaves it UNSET on a target
/// with no CAS at all (thumbv6m reports no `target_has_atomic`), so absent
/// inside a build script means "no CAS".
fn no_cas_probe_rustflags(
    target: &str,
    in_build_script: bool,
    has_atomic: Option<&str>,
) -> Option<String> {
    if !in_build_script {
        return None;
    }
    if has_atomic
        .unwrap_or("")
        .split(',')
        .any(|w| w.trim() == "ptr")
    {
        return None;
    }
    Some(format!(
        "target.{target}.rustflags=[\"--cfg\", \"portable_atomic_unsafe_assume_single_core\"]"
    ))
}

/// What the nested probe `cargo build` must not inherit from the build that
/// runs this build script, beyond [`NESTED_CARGO_LOCK_ENV`]. See the comments
/// at the call site.
const NESTED_CARGO_ENV_STRIP: [&str; 8] = [
    "RUSTFLAGS",
    "CARGO_BUILD_RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_BUILD_TARGET",
    "CARGO_BUILD_TARGET_DIR",
    "MAKEFLAGS",
    "CARGO_MAKEFLAGS",
    "MAKELEVEL",
];

/// What NO cargo run from inside a build may inherit, because each names a
/// LOCK the outer build is holding.
///
/// `CARGO_BUILD_BUILD_DIR` (phase-559 W10): cargo takes an exclusive lock on
/// its build-dir for `build`/`check`/`rustc` and holds it for the whole build.
/// That includes the time it spends waiting on this build script. A nested
/// `cargo build` that inherits the variable blocks on that lock ("Blocking
/// waiting for file lock on build directory"), and neither side ever moves.
/// Measured: a metadata probe sharing one build-dir hung 3 h, with the nested
/// `cargo build -p nros` blocked in the kernel's file-lock wait. On cargo 1.99 `metadata`
/// and `locate-project` do not take the lock, and they get the same treatment
/// anyway so that no call site has to know which subcommands do.
pub const NESTED_CARGO_LOCK_ENV: [&str; 1] = ["CARGO_BUILD_BUILD_DIR"];

/// The ONE way to run cargo from a build script: the cargo that is running
/// this build (`$CARGO`, else `cargo` on PATH), with every variable in
/// [`NESTED_CARGO_LOCK_ENV`] removed. Gate:
/// `check-nested-cargo-build-dir` (`scripts/check/`) refuses a build-context
/// cargo spawn made any other way, and `just check shared-build-dir` runs a
/// real nested build under a shared build-dir with a timeout.
pub fn nested_cargo() -> Command {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    for var in NESTED_CARGO_LOCK_ENV {
        cmd.env_remove(var);
    }
    cmd
}

/// The `Cargo.lock` the nested `cargo build -p <crate>` would resolve.
///
/// `cargo locate-project --workspace` answers it exactly, which a path-prefix
/// test cannot: `packages/cli` is a separate workspace INSIDE this repo
/// (issue 0616), and an out-of-tree consumer's workspace is somewhere else
/// entirely. `locate-project` takes no `--locked` and writes nothing.
fn workspace_lockfile() -> Result<PathBuf, Error> {
    let out = nested_cargo()
        .arg("locate-project")
        .arg("--workspace")
        .arg("--message-format=plain")
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    if !out.status.success() {
        return Err(Error::CargoMetadata(
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    let manifest = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
    let lock = manifest
        .parent()
        .ok_or(Error::MalformedMetadata("workspace root"))?
        .join("Cargo.lock");
    if !lock.is_file() {
        return Err(Error::MalformedMetadata("workspace Cargo.lock"));
    }
    Ok(lock)
}

/// Snapshot of the outer workspace's `Cargo.lock`, restored if the nested
/// build moved it.
///
/// Issue 1307's guard. The nested probe once injected a `[patch]` the outer
/// lock could not record, which made the nested cargo rewrite that lock; the
/// injection is gone (phase-561), and this stays as the observable invariant:
/// after
/// the probe, the file is byte-identical to what it was before, and if it was
/// not, the build says so.
///
/// It restores rather than fails: the probe's job is to report a size, and the
/// size it reports is correct either way. Leaving a tracked file dirty is the
/// part that is not.
struct WorkspaceLockGuard {
    path: Option<PathBuf>,
    bytes: Vec<u8>,
}

impl WorkspaceLockGuard {
    fn snapshot() -> Self {
        match workspace_lockfile().and_then(|p| {
            let b = std::fs::read(&p)?;
            Ok((p, b))
        }) {
            Ok((path, bytes)) => Self {
                path: Some(path),
                bytes,
            },
            Err(_) => Self {
                path: None,
                bytes: Vec::new(),
            },
        }
    }

    fn restore_if_moved(&self) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(now) = std::fs::read(path) else { return };
        if now == self.bytes {
            return;
        }
        match write_atomic(path, &self.bytes) {
            Ok(()) => println!(
                // issue 1307.
                "cargo:warning=nros-sizes-build: the nested size probe rewrote {} \
                 and it has been restored — the lockfile redirect did not take \
                 effect; check whether this cargo honours \
                 `resolver.lockfile-path`",
                path.display()
            ),
            Err(e) => println!(
                // issue 1307.
                "cargo:warning=nros-sizes-build: the nested size probe rewrote {} \
                 and it could NOT be restored ({e}); `git checkout -- {}` \
",
                path.display(),
                path.display()
            ),
        }
    }
}

/// Phase 118.E.2: intersect consumer's active features with the probed
/// crate's declared features.
///
/// Algorithm:
///
/// 1. Read consumer's `CARGO_FEATURE_<NAME>=1` env vars (via
///    [`forwarded_features`]) — the names the outer cargo activated on
///    the consumer crate.
/// 2. Run `cargo metadata --format-version=1 --no-deps` from
///    `CARGO_MANIFEST_DIR` to list workspace packages. Walk packages
///    for one named `crate_name` (the probed crate) and read its
///    `features` table (the full feature universe declared in its
///    `Cargo.toml`).
/// 3. Return the intersection — features the consumer activated AND
///    the probed crate actually declares. Anything else would cause
///    `cargo build --features <unknown>` to error.
///
/// Returns an empty Vec (not an error) if the probed crate isn't
/// listed in the workspace metadata; isolated-mode callers fall back
/// to identity forwarding in that case via [`forwarded_features`].
fn resolved_features_for(crate_name: &str) -> Result<Vec<String>, Error> {
    use std::collections::HashSet;

    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| Error::MalformedMetadata("CARGO_MANIFEST_DIR"))?;

    let output = nested_cargo()
        .arg("metadata")
        .arg("--format-version=1")
        .arg("--no-deps")
        .current_dir(&manifest_dir)
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;

    if !output.status.success() {
        return Err(Error::CargoMetadata(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }

    let meta: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| Error::CargoMetadata(format!("invalid JSON: {e}")))?;

    let packages = meta
        .get("packages")
        .and_then(|p| p.as_array())
        .ok_or(Error::MalformedMetadata("packages"))?;

    let declared: HashSet<String> = packages
        .iter()
        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(crate_name))
        .and_then(|p| p.get("features"))
        .and_then(|f| f.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    if declared.is_empty() {
        // Crate not listed in `--no-deps` workspace metadata (e.g. a
        // git or registry dep). Caller's fallback handles it.
        return Ok(Vec::new());
    }

    // issue 0665 — forward what the caller's feature table TURNS ON in the
    // probed crate, not just the names the two happen to share.
    //
    // Name-intersection alone silently under-forwards whenever a caller's
    // feature enables a DIFFERENTLY-NAMED feature of the probed crate. That is
    // exactly what `nros-c` did when this was written:
    //
    //     std = ["alloc", "nros/std", "nros/env", "nros-node/std", …]
    //
    // Before phase-359 W10, `nros/std` implied `env`, so forwarding the shared
    // name `std` happened to reproduce the caller's configuration. W10 made
    // `env` an independent capability — correctly — and the probe then built
    // the facade WITHOUT it while the consumer linked WITH it. The measured
    // `ExecutorInlineStorage` came out 16 bytes (one fat pointer) short, and
    // `EXECUTOR_OPAQUE_U64S` with it: 11189 where the linked type needs 11191.
    // The `nros-c` assert caught it; on the C side the same number sizes a
    // caller's `_opaque` buffer, where too small is a silent overrun.
    //
    // So also read the caller's own `[features]` table and collect every
    // `<probed-crate>/<feat>` an ACTIVE caller feature enables. Deterministic,
    // local, no second cargo invocation — and it states the rule the manifest
    // already encodes rather than inferring one from names.
    let extra = features_enabled_on_dep(&manifest_dir, crate_name).unwrap_or_default();
    let mut forwarded = merge_forwarded(forwarded_features(), extra, &declared);

    // And what the LINKED build unified that the caller's own features do not
    // explain (see `foreign_features`). The probed crate publishes it as
    // `links` metadata; a crate that does not publish it forwards as before.
    if let Some(unified) = unified_features(crate_name) {
        forwarded.extend(foreign_features(&unified, packages, crate_name, &forwarded));
        forwarded.sort();
        forwarded.dedup();
    }
    Ok(forwarded)
}

/// Where `nros`'s build script publishes the features the linked build
/// unified (`cargo:probe_features`, under `links = "nros"`), as its direct
/// dependents' build scripts see it. Cargo re-runs a dependent's build script
/// when that dependency's build changes, so no `rerun-if-env-changed` is needed.
const NROS_UNIFIED_FEATURES_ENV: &str = "DEP_NROS_PROBE_FEATURES";

/// The probed crate's published unified features, when it publishes them.
/// Only `nros` does; any other probed crate forwards as before.
fn unified_features(crate_name: &str) -> Option<String> {
    (crate_name == "nros")
        .then(|| env::var(NROS_UNIFIED_FEATURES_ENV).ok())
        .flatten()
}

/// A feature name as cargo spells it in `CARGO_FEATURE_*`: lowercase, `-`
/// as `_`. Only for comparing; the probe passes the declared spelling.
fn feature_norm(name: &str) -> String {
    name.to_ascii_lowercase().replace('-', "_")
}

/// The features the LINKED build unified on the probed crate and its direct
/// dependencies that the caller's own features do not explain, spelled for the
/// probe's `--features` (`feat`, or `<dependency>/feat`).
///
/// `unified` is the probed crate's `links` metadata (see
/// [`unified_features`]): its own features and, as `<crate>/feat`, those
/// of each direct dependency that publishes them, all in `CARGO_FEATURE_*`
/// spelling. `own` is what the caller forwards already ([`merge_forwarded`]),
/// BEFORE the size-neutral features are dropped. `packages` is `cargo
/// metadata`'s package list, for the feature tables.
///
/// Feature unification is why this exists: another crate in the same graph,
/// a dev-dependency included, can turn on `nros/rosout` or
/// `nros-rmw-cffi/safety-e2e`, and the linked types then outgrow what a probe
/// built from the caller's own features measured.
///
/// Only the UNEXPLAINED remainder is returned. Everything the caller's own
/// features turn on, through the probed crate's feature table and its
/// dependencies' (the closure cargo itself takes), is left out, so a build
/// with no foreign unification forwards exactly what it did before and keeps
/// its probe key. That also keeps a size-neutral feature's implications (what
/// `profile-mode` turns on in `nros-node` and `nros-rmw`) from splitting the
/// key the neutral feature was dropped from.
fn foreign_features(
    unified: &str,
    packages: &[serde_json::Value],
    probed: &str,
    own: &[String],
) -> Vec<String> {
    use std::collections::{HashMap, HashSet};

    let package = |name: &str| {
        packages
            .iter()
            .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name))
    };
    // A package's feature table, keyed by the normalized name.
    let table = |name: &str| -> HashMap<String, (String, Vec<String>)> {
        package(name)
            .and_then(|p| p.get("features"))
            .and_then(|f| f.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        let items = v
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|i| i.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        (feature_norm(k), (k.clone(), items))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // A package's normal dependencies: the key a feature item names
    // (`rename`, else the crate name) → the crate name, plus what the
    // dependency declaration itself turns on.
    struct Dep {
        key: String,
        krate: String,
        features: Vec<String>,
        default: bool,
    }
    let deps = |name: &str| -> Vec<Dep> {
        package(name)
            .and_then(|p| p.get("dependencies"))
            .and_then(|d| d.as_array())
            .map(|a| {
                a.iter()
                    .filter(|d| d.get("kind").is_none_or(|k| k.is_null()))
                    .filter_map(|d| {
                        let krate = d.get("name")?.as_str()?.to_string();
                        let key = d
                            .get("rename")
                            .and_then(|r| r.as_str())
                            .map_or_else(|| krate.clone(), str::to_string);
                        let features = d
                            .get("features")
                            .and_then(|f| f.as_array())
                            .map(|f| {
                                f.iter()
                                    .filter_map(|i| i.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let default = d
                            .get("uses_default_features")
                            .and_then(|u| u.as_bool())
                            .unwrap_or(true);
                        Some(Dep {
                            key,
                            krate,
                            features,
                            default,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    // What the caller's own features explain: (crate, normalized feature).
    let mut explained: HashSet<(String, String)> = HashSet::new();
    let mut queue: Vec<(String, String)> = own
        .iter()
        .map(|f| (probed.to_string(), feature_norm(f)))
        .collect();
    for d in deps(probed) {
        queue.extend(
            d.features
                .iter()
                .map(|f| (d.krate.clone(), feature_norm(f))),
        );
        if d.default {
            queue.push((d.krate.clone(), "default".to_string()));
        }
    }
    let mut tables: HashMap<String, HashMap<String, (String, Vec<String>)>> = HashMap::new();
    while let Some((krate, feat)) = queue.pop() {
        if !explained.insert((krate.clone(), feat.clone())) {
            continue;
        }
        let items = tables
            .entry(krate.clone())
            .or_insert_with(|| table(&krate))
            .get(&feat)
            .map(|(_, items)| items.clone())
            .unwrap_or_default();
        for item in items {
            if item.starts_with("dep:") {
                continue;
            }
            match item.split_once('/') {
                Some((key, f)) => {
                    let key = key.trim_end_matches('?');
                    let dep = deps(&krate)
                        .into_iter()
                        .find(|d| d.key == key)
                        .map_or_else(|| key.to_string(), |d| d.krate);
                    queue.push((dep, feature_norm(f)));
                }
                None => queue.push((krate.clone(), feature_norm(&item))),
            }
        }
    }

    let probed_deps = deps(probed);
    let mut out = Vec::new();
    for item in unified.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let (krate, feat) = match item.split_once('/') {
            Some((k, f)) => (k.to_string(), f),
            None => (probed.to_string(), item),
        };
        let norm = feature_norm(feat);
        if explained.contains(&(krate.clone(), norm.clone())) {
            continue;
        }
        // The declared spelling; a name the crate does not declare (an implicit
        // optional-dependency feature cargo also reports) is not forwardable.
        let Some((declared, _)) = tables
            .entry(krate.clone())
            .or_insert_with(|| table(&krate))
            .get(&norm)
            .cloned()
        else {
            continue;
        };
        if krate == probed {
            out.push(declared);
        } else if let Some(d) = probed_deps.iter().find(|d| d.krate == krate) {
            out.push(format!("{}/{declared}", d.key));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The probe's feature list — issue 0665.
///
/// `base` is what the caller's own `CARGO_FEATURE_*` say; `extra` is what its
/// feature table turns on in the probed crate under OTHER names (the half that
/// was missing); `declared` is what the probed crate actually has, because
/// `cargo build --features <unknown>` is an error.
///
/// Split out from `resolved_features_for` so the rule can be tested without a
/// `cargo metadata` call — the first version of this fix was exercised only
/// through the parser, and deleting the wiring left every test green.
fn merge_forwarded(
    base: Vec<String>,
    extra: Vec<String>,
    declared: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut out: Vec<String> = base
        .into_iter()
        .chain(extra)
        .filter(|f| declared.contains(f))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Produce a path-safe slug from `rustc -V` (or `$CARGO_BUILD_RUSTC -V`
/// when set) for use as a probe target dir suffix. Keeps probe
/// artefacts from different rustc versions / channels from colliding.
/// Stable short key for a probe dir: everything that changes the probe's ANSWER
/// other than the toolchain (which the caller adds separately).
///
/// FNV-1a rather than a hashing crate: this crate is deliberately dependency-free
/// so a build script can use it without dragging a graph along.
/// Record the inputs behind a probe directory's key, next to the artifacts.
///
/// See the call site for why (phase-353 W4). Written once and never updated.
fn write_key_provenance(dir: &Path, target: &str, features: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let mut body = String::new();
    // phase-353 W4.
    body.push_str("# nros sizes-probe key inputs. Diagnostic only.\n");
    body.push_str("# Written once, when this directory was first created.\n");
    body.push_str(&format!("rustc\t{}\n", rustc_version_slug()));
    body.push_str(&format!("target\t{target}\n"));
    let mut sorted: Vec<&str> = features.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    body.push_str(&format!("features\t{}\n", sorted.join(",")));
    for (k, v) in knob_identity() {
        body.push_str(&format!("knob\t{k}={v}\n"));
    }
    match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join("nros-probe-key-inputs.txt"))
    {
        Ok(mut f) => f.write_all(body.as_bytes()),
        // Already recorded by whoever created the directory first.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

fn probe_key(target: &str, features: &[String]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: &[u8]| {
        for byte in b {
            h ^= u64::from(*byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(target.as_bytes());
    // Sorted so feature ORDER cannot split an otherwise-identical probe.
    let mut sorted: Vec<&str> = features.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    for f in sorted {
        mix(b"\x1f");
        mix(f.as_bytes());
    }
    // issue 0528 — the SIZING KNOBS are part of the identity too.
    //
    // The probe measures `ExecutorInlineStorage`, whose size depends on
    // `NROS_EXECUTOR_MAX_CBS` and friends. Since issue 0460 those knobs resolve
    // from the env OR from Zephyr's `$DOTCONFIG`, so two leaves can share a
    // (rustc, target, features) key and still compile different-sized
    // executors: `examples/workspaces/features/src/zephyr_rust_*_entry` set
    // `CONFIG_NROS_EXECUTOR_MAX_CBS=16` while `examples/zephyr/rust/*` take the
    // default 4.
    //
    // Sharing a probe dir across that difference is order-dependent corruption:
    // whichever leaf probes FIRST writes the sizes, and if it was the 4-CBS one
    // the 16-CBS leaf then compiles against a constant too small for its own
    // storage and dies on nros-c's `EXECUTOR_OPAQUE_U64S too small` assert. It
    // survives a clean rebuild of the failing leaf because the poisoned dir is
    // the SHARED one, which is why this looked like a latent condition.
    //
    // The comment above this function already says "sharing without this key is
    // worse than not sharing" — this is the other half of the key it was
    // talking about.
    for (k, v) in knob_identity() {
        mix(b"\x1e");
        mix(k.as_bytes());
        mix(b"=");
        mix(v.as_bytes());
    }
    format!("{h:016x}")
}

/// Every input that can change a probed SIZE, resolved the same two ways the
/// consuming crate resolves them (issue 0460): explicit `NROS_*` env, else the
/// matching `CONFIG_NROS_*` line in Zephyr's `$DOTCONFIG`.
///
/// Returned sorted so the key cannot split on iteration order. Deliberately
/// broad — an unknown-but-set `NROS_*` knob keys the probe rather than silently
/// sharing with a build that did not set it.
/// Environment variables that start `NROS_` but CANNOT change a probed size.
///
/// phase-353 W4. `knob_identity()` sweeps every `NROS_*` in the environment,
/// which is the right default for an UNKNOWN knob (issue 0528: a knob that
/// changes a size and does not key the probe is order-dependent corruption).
/// But most of what is set here is BUILD ORCHESTRATION, and some of it is
/// different on every run.
///
/// # The measurement that produced this list
///
/// 25 probe directories from one `build-test-fixtures lane=linux`, all on ONE
/// target triple, 19 of them sharing the SAME feature set. 35 knobs varied
/// inside that group of 19 and not one was a sizing knob:
///
/// ```text
/// NROS_BUILD_LOG_DIR    .../logs/20260815-111859-1157807-9133   <- timestamp+pid
/// NROS_WS_RECORDS_FILE  .../ws-linux-20260815-112230-1214903-group-10.records
/// NROS_FIXTURE_ID       11 values
/// NROS_KIND_*           ~20 per-kind marker strings
/// NROS_BUILD_JOBS       24 vs 6
/// ```
///
/// The timestamped ones are the reason the directory grows without bound: they
/// differ on EVERY run, so every fixture build mints probe keys that can never
/// be reused. Measured 2026-08-15: 110 sub-key directories holding 18 distinct
/// `nros-core` identities, 37 GB, where one lane creates only 25.
///
/// This is issue 0491's class one layer up — never fingerprint on a value that
/// is a location or a session, because it is compared as TEXT. There it split
/// cargo fingerprints; here it splits probe directories.
///
/// # The rule
///
/// Anything NOT listed keys the probe exactly as before, so forgetting to add a
/// name here costs a wasted directory, never corruption. Every entry carries an
/// argument, and the four names that must NEVER be excluded are asserted in
/// tests — each points at a FILE whose CONTENT carries sizing knobs, so
/// excluding them would reintroduce issue 0528 by a new route:
/// `NROS_BOARD_TOML`, `NROS_PLATFORMS_DIR`, `NROS_MODEL_DIR`, `NROS_HOME`.
const KNOBS_THAT_CANNOT_CHANGE_A_SIZE: &[(&str, &str)] = &[
    // --- orchestration, measured to vary run-to-run or leaf-to-leaf ---
    (
        "NROS_FIXTURE_ID",
        "which fixture is being built; 11 values in one lane",
    ),
    (
        "NROS_WS_RECORDS_FILE",
        "TIMESTAMPED workspace records path; differs every run",
    ),
    ("NROS_JOBSERVER", "make jobserver handshake flag"),
    ("NROS_COMPILE_CHECK_POOL", "compile-check parallelism"),
    (
        "NROS_METADATA_PROBE_CACHE",
        "whether the metadata probe may reuse its cache",
    ),
    (
        "NROS_SKIP_VERSION_CHECK",
        "a check toggle, not an input to any type",
    ),
    (
        "NROS_CMAKE_EXTRA_DEFS",
        "cmake -D flags for the C/C++ lane; no Rust type reads them",
    ),
    ("NROS_CLI", "path to the built nros binary"),
    ("NROS_CLI_BIN", "path to the built nros binary"),
    ("NROS_REPO_ROOT", "the checkout root"),
    ("NROS_REPO_DIR", "the checkout root"),
    // --- stable path plumbing: costs nothing on one host, splits across
    //     checkouts, CI images and $TMPDIR layouts ---
    (
        "NROS_C_INCLUDE",
        "header dir for the C lane; no Rust type reads it",
    ),
    (
        "NROS_CPP_INCLUDE",
        "header dir for the C++ lane; no Rust type reads it",
    ),
    ("NROS_PLATFORM_CFFI_INCLUDE", "platform C header dir"),
    (
        "NROS_PLATFORM_POSIX_SRC",
        "C source dir for the posix platform shim",
    ),
    (
        "NROS_PLATFORM_FREERTOS_SRC",
        "C source dir for the FreeRTOS platform shim",
    ),
    (
        "NROS_PLATFORM_THREADX_SRC",
        "C source dir for the ThreadX platform shim",
    ),
    ("NROS_LAN9118_LWIP_DIR", "vendored driver source dir"),
    ("NROS_VIRTIO_NET_NETX_DIR", "vendored driver source dir"),
    // ~~`NROS_ESP_IDF_WORKSPACE`~~ and ~~`NROS_ESP_IDF_ENV_SHIM`~~ were here until
    // phase-468 W2 retired the ESP-IDF port. Nothing exports them now, so the
    // rows excluded a name no probe could ever see — inert, but a dead
    // declaration, which is the class this phase exists to remove.
    ("NROS_ZEPHYR_BUILD_ROOT", "where Zephyr builds go"),
    ("NROS_ZEPHYR_CCACHE_DIR", "ccache location"),
    ("NROS_ZEPHYR_CCACHE_TEMPDIR", "ccache scratch location"),
    (
        "NROS_KEEP_CACHES",
        "whether a gate keeps its caches in the shared store (phase-543 W4); \
         where a build lives, never what it builds",
    ),
    // --- #6178: measured splitting identical size tables on a gate host's
    //     tree (NROS_SCCACHE_REAL in 4 identical-table groups). The harvest
    //     keeps each keyed because a build input NAMES it, so each is argued
    //     here instead ---
    (
        "NROS_SCCACHE_REAL",
        "which sccache wraps the C compiler (its one reader, Cyclone's \
         ProvideCycloneDDS.cmake, sets CMAKE_C_COMPILER_LAUNCHER from it); a \
         launcher decides who runs the compile, never what is compiled, and no \
         probed size is a C layout",
    ),
    (
        "NROS_OFFLINE",
        "whether provisioning may use the network; its only mention in a build \
         input is prose in packages/boards/board-support.toml's probe notes, \
         and it decides where a source comes from, never what is compiled",
    ),
];

/// Knobs whose value is a FILE, keyed by the file's CONTENT, not its path.
///
/// `NROS_SIZING_DESCRIPTOR` names a descriptor that `nros configure` writes
/// beside each image, so a copied-out leaf (`template-copy-out`, a scaffold)
/// names a different path on every run while saying the same thing. Keyed by
/// path, every such run minted a new probe directory (measured 2026-11-07).
/// Keyed by content, the same descriptor shares a probe, and a CHANGED
/// descriptor at the same path now splits it, which the path never did.
const KNOBS_KEYED_BY_CONTENT: &[&str] = &["NROS_SIZING_DESCRIPTOR"];

fn content_identity(path: &str) -> String {
    match std::fs::read(path) {
        Ok(bytes) => {
            let keyed = descriptor_class_text(path, &bytes);
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in keyed.as_deref().unwrap_or(&bytes) {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            format!("content:{h:016x}")
        }
        // Unreadable: the path is all there is to key on.
        Err(_) => path.to_string(),
    }
}

/// Issue 2838 -- a sizing descriptor keys the probe by its BUILD CLASS text
/// (`nros_sizing_descriptor::as_build_class`), not by its bytes.
///
/// Since each C/C++ image got its own configure (issue 2702), each image names
/// its own descriptor, and `[meta] entry` -- the image's own name -- made every
/// one of them a different probe, however identical the facts. `entry` names
/// the image rather than describing it, and no consumer reads it: that is the
/// argument RFC-0100 D13 already made for the cargo road's shared target dirs,
/// and the class copy is its one spelling, so the probe takes it rather than
/// growing a second list of "fields that do not size anything". Every OTHER
/// field still keys the probe. The ones that look like names are not: the
/// readers join endpoints to the sub arena by `topic`, gate on `[meta] basis`
/// and count `sched_tasks` (nros-node's `build/sub_arena.rs`, nros-rmw-xrce-cffi's
/// build script), so a key that dropped them could hand one image another's
/// sizes. `a_sizing_descriptor_reader_never_reads_the_entry_name` holds the
/// premise.
///
/// `None` when the bytes are not a descriptor this reader can parse: the raw
/// bytes key then, which never shares wrongly.
fn descriptor_class_text(path: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let desc = nros_sizing_descriptor::parse(text, Path::new(path)).ok()?;
    let (_, class) = nros_sizing_descriptor::as_build_class(&desc, "class").ok()?;
    Some(class.into_bytes())
}

/// Whole FAMILIES that cannot change a probed size.
///
/// A prefix is used only where every member is generated by one producer and is
/// uniform by construction, so a future member needs no fresh argument. Listing
/// `NROS_KIND_*`'s ~20 members individually would be honest but would also mean
/// the list rots the next time the fixture driver gains a kind.
///
/// A prefix must never shadow one of the protected names above; a test asserts
/// it does not.
const KNOB_PREFIXES_THAT_CANNOT_CHANGE_A_SIZE: &[(&str, &str)] = &[
    (
        "NROS_KIND_",
        "per-build-kind marker strings from the fixture driver (`NROS_KIND_CARGO`, \
         `NROS_KIND_ZENOHD`, …) — each is the literal kind name, never a size",
    ),
    (
        "NROS_BUILD_",
        "build orchestration: job counts and TIMESTAMPED log dirs \
         (`NROS_BUILD_LOG_DIR` carries a timestamp and pid, so it differs every run)",
    ),
    (
        "NROS_GATE_",
        "the gate harness (phase-543): lane, job count, CPU share, the unit being \
         run and a per-test skip ledger whose path carries a pid, so it differs \
         every run. Measured 2026-11-07: ~160 probe keys in one day of `ci gate`",
    ),
    (
        "NROS_CHECK_",
        "gate verdict policy (`NROS_CHECK_SKIP_STRICT` turns a skip into a red); \
         it decides what a gate reports, never what a crate compiles",
    ),
];

/// True when `name` is argued not to reach any probed size.
///
/// Two sources: the hand-argued rows above, and the HARVESTED orchestration
/// names (issue 2840). The hand list was written from one 2026-08-15
/// measurement; by 2026-11-24 about 28 orchestration names it did not know
/// (`NROS_FIXTURE_FAILED_ROWS` per lane, `NROS_SUBMODULE_PIN_BASELINE` per base
/// commit, `NROS_RUNNER_*` per runner) split 22 of 271 keys on the 118 runner's
/// fixture tree. A harvest keeps up where a hand list cannot; its argument and
/// its self-test are in the generator.
fn knob_is_excluded(name: &str) -> bool {
    KNOBS_THAT_CANNOT_CHANGE_A_SIZE
        .iter()
        .any(|(n, _)| *n == name)
        || ORCHESTRATION_KNOBS.contains(&name)
        || KNOB_PREFIXES_THAT_CANNOT_CHANGE_A_SIZE
            .iter()
            .any(|(p, _)| name.starts_with(p))
}

fn knob_identity() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = env::vars()
        .filter(|(k, _)| k.starts_with("NROS_") && !k.starts_with("NROS_SIZES_"))
        // phase-353 W4 — drop the names and families argued above.
        // Everything else still keys.
        .filter(|(k, _)| !knob_is_excluded(k))
        .map(|(k, v)| {
            if KNOBS_KEYED_BY_CONTENT.contains(&k.as_str()) {
                let id = content_identity(&v);
                (k, id)
            } else {
                (k, v)
            }
        })
        .collect();
    // Zephyr's Kconfig reaches the crate through `$DOTCONFIG`, so it reaches the
    // SIZE too — and a leaf that sets a knob there sets nothing in the env.
    if let Some(dotconfig) = env::var_os("DOTCONFIG")
        && let Ok(text) = std::fs::read_to_string(&dotconfig)
    {
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("CONFIG_NROS_")
                && let Some((name, value)) = rest.split_once('=')
            {
                out.push((format!("CONFIG_NROS_{name}"), value.to_string()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn rustc_version_slug() -> String {
    let rustc = env::var_os("CARGO_BUILD_RUSTC")
        .or_else(|| env::var_os("RUSTC"))
        .unwrap_or_else(|| "rustc".into());
    let output = Command::new(&rustc).arg("-V").output();
    let version = output
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_else(|| "unknown".to_string());
    // Sanitize: keep [A-Za-z0-9._-], replace others with '-'.
    let mut slug = String::with_capacity(version.len());
    for c in version.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
            slug.push(c);
        } else {
            slug.push('-');
        }
    }
    if slug.is_empty() {
        slug.push_str("unknown");
    }
    slug
}

/// Phase 119.1: merge `new_values` against any matching `#define NAME N`
/// already present in `header_path`, taking the max of each pair. Returns
/// the merged map.
///
/// `header_prefix` is prepended to each `new_values` key when matching
/// against the header's `#define NAME N` lines — e.g. probed key
/// `EXECUTOR_SIZE` matches header define `NROS_EXECUTOR_SIZE` when
/// `header_prefix = "NROS_"`. Pass an empty string for an exact match.
///
/// Rationale: each consumer crate (`nros-c`, `nros-cpp`) writes its
/// generated header into the package source tree. Multiple cmake builds
/// (posix/zenoh, posix/xrce, freertos, threadx-riscv, ...) all run in
/// sequence against the same source tree and overwrite the header. The
/// installed library variants then have target-specific sizes that
/// don't match the last-write-wins header → memory corruption when the
/// C/C++ wrapper allocates opaque storage smaller than what the linked
/// Rust runtime actually writes.
///
/// Taking the max across all variants makes the shared header a safe
/// upper bound — every variant fits. Wastes a few bytes per executor
/// on variants whose actual size is smaller; correctness > frugality
/// for the public include path.
pub fn merge_header_max_values(
    header_path: &Path,
    header_prefix: &str,
    new_values: &HashMap<String, u64>,
) -> HashMap<String, u64> {
    let existing = read_header_defines(header_path).unwrap_or_default();
    let mut merged = new_values.clone();
    // Pull existing header values into the merged map (stripping the
    // header_prefix). Also covers the case where the current probe
    // returned an empty map (e.g. `cargo check --no-default-features`):
    // we still preserve the prior header values.
    for (full_key, &old_val) in &existing {
        let Some(key) = full_key.strip_prefix(header_prefix) else {
            continue;
        };
        let entry = merged.entry(key.to_string()).or_insert(0);
        if old_val > *entry {
            *entry = old_val;
        }
    }
    merged
}

/// Parse `#define NAME N` lines from a C header. Used by
/// [`merge_header_max_values`] to recover prior probe results before
/// overwriting the file.
pub fn read_header_defines(header_path: &Path) -> Result<HashMap<String, u64>, Error> {
    let text = std::fs::read_to_string(header_path)?;
    let mut out = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("#define") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(value_str) = parts.next() else {
            continue;
        };
        let Ok(value) = value_str.parse::<u64>() else {
            continue;
        };
        out.insert(name.to_string(), value);
    }
    Ok(out)
}

/// Phase 119.3: derive a deterministic variant slug from the consumer
/// crate's active cargo features. Used by `nros-c`/`nros-cpp` build
/// scripts to scope per-build generated headers under
/// `$CARGO_TARGET_DIR/nros-{c,cpp}-generated/<slug>/`.
///
/// The slug is the sorted, underscore-joined list of all features
/// (lowercase-with-dashes). Example with rmw-zenoh + platform-posix +
/// ros-humble + std:
///   `platform-posix_rmw-zenoh_ros-humble_std`
///
/// Sorting makes the slug independent of cargo's iteration order.
/// Returns `"default"` when no features are set (workspace-default
/// `cargo check`).
pub fn variant_slug_from_env() -> String {
    let mut features = forwarded_features();
    if features.is_empty() {
        return "default".to_string();
    }
    features.sort();
    features.join("_")
}

/// Collect feature names the consumer build script was invoked with.
///
/// Cargo exposes them as `CARGO_FEATURE_<NAME>=1` env vars with name
/// upper-cased and `-` replaced by `_`. Reverse the transform so the
/// nested invocation sees the original lowercase-with-dashes form.
/// Features of `dep` that the CALLER's active features enable — issue 0665.
///
/// Reads the caller's own `Cargo.toml` `[features]` table and, for every
/// feature cargo says is active (`CARGO_FEATURE_*`), collects the `dep/<feat>`
/// entries it lists. This is the half `forwarded_features()` cannot see: a
/// caller feature named `std` may enable `nros/env`, and no amount of comparing
/// names will reveal it.
///
/// Best-effort by design: an unreadable or unparsable manifest yields nothing
/// extra and the name-intersection behaviour stands, because under-forwarding
/// is what this fixes and a hard error here would break every probe that reads
/// a manifest shape this simple parser does not expect.
fn features_enabled_on_dep(manifest_dir: &str, dep: &str) -> Result<Vec<String>, Error> {
    let text = std::fs::read_to_string(Path::new(manifest_dir).join("Cargo.toml"))
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;

    let table = parse_features_table(&text);
    let prefix = format!("{dep}/");

    // Cargo feature unification is TRANSITIVE, so this walk has to be. A first
    // version collected only the `dep/<feat>` items written DIRECTLY on an
    // active row, which reads `std = ["alloc", "nros/env", ...]` correctly and
    // `std = ["alloc", "env", ...]` — where the caller's OWN `env` feature is
    // what enables `nros/env` — as forwarding nothing.
    //
    // That is not hypothetical either: phase-359 W10 rewrote `nros-c`'s row from
    // the first shape to the second, and the probe silently went back to
    // measuring an env-less `ExecutorInlineStorage` — 16 bytes short, the exact
    // regression issue 0665 exists to prevent, reintroduced by a refactor the
    // gate could not see. Same shape as the one-line-per-feature parser that
    // issue fixed: a parse that depends on how the author chose to spell an
    // equivalent feature set is not a parse.
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut queue: Vec<String> = forwarded_features();
    let mut out = Vec::new();
    while let Some(feat) = queue.pop() {
        if !seen.insert(feat.clone()) {
            continue;
        }
        let Some(items) = table.get(&feat) else {
            continue;
        };
        for item in items {
            match item.strip_prefix(&prefix) {
                Some(f) if !f.is_empty() => out.push(f.to_string()),
                // A bare name is one of THIS crate's own features; follow it.
                // Anything with a `/` belongs to some other dependency.
                _ if !item.contains('/') => queue.push(item.clone()),
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Parse a `[features]` table into `feature -> items`.
///
/// issue 0665 — the original parser took one line per feature, so every
/// manifest that WRAPS its array was silently read as empty. That is not
/// hypothetical formatting: `nros-c`'s `std` happens to be one line and
/// `nros-cpp`'s is not, so the first fix worked for the crate that reported the
/// bug and did nothing for its sibling — which forwards `nros/env` and
/// `nros-node/env` from a wrapped array and carries the same
/// `CPP_EXECUTOR_OPAQUE_U64S` assert. A parse that depends on where somebody
/// put a newline is not a parse.
///
/// Best-effort by design: a shape this simple parser does not expect yields
/// nothing rather than an error, because under-forwarding is what the caller
/// fixes and a hard error here would break every probe.
fn parse_features_table(text: &str) -> std::collections::HashMap<String, Vec<String>> {
    let mut table: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut in_features = false;
    // The feature whose array is still open across lines, if any.
    let mut open_row: Option<String> = None;
    for line in text.lines() {
        // Strip a trailing comment; `#` never appears inside these values, and
        // `nros-cpp` puts several paragraphs of them INSIDE the array.
        let raw = match line.find('#') {
            Some(i) => &line[..i],
            None => line,
        };
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if open_row.is_none() && t.starts_with('[') && t.ends_with(']') && !t.contains('=') {
            // A table header (`[features]`, `[dependencies]`), not an array.
            in_features = t == "[features]";
            continue;
        }
        if !in_features {
            continue;
        }

        let (name, body) = match &open_row {
            // Continuation of a wrapped array.
            Some(name) => (name.clone(), t),
            None => {
                let Some((name, rest)) = t.split_once('=') else {
                    continue;
                };
                let name = name.trim().trim_matches('"').to_string();
                // An array is still open when the line has `[` and no closing `]`.
                if rest.contains('[') && !rest.contains(']') {
                    open_row = Some(name.clone());
                }
                (name, rest)
            }
        };

        let entry = table.entry(name).or_default();
        for item in body.split(&['[', ']', ',', '"'][..]) {
            let item = item.trim();
            if !item.is_empty() && item != "=" {
                entry.push(item.to_string());
            }
        }
        if open_row.is_some() && body.contains(']') {
            open_row = None;
        }
    }
    table
}

fn forwarded_features() -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in env::vars() {
        if v != "1" {
            continue;
        }
        let Some(rest) = k.strip_prefix("CARGO_FEATURE_") else {
            continue;
        };
        out.push(rest.to_ascii_lowercase().replace('_', "-"));
    }
    out
}

/// Extract the sizes of every defined symbol with the given prefix from an rlib.
///
/// An rlib is an `ar` archive of object files (plus a `lib.rmeta` metadata
/// member). This walks each object member, iterates its defined symbols, and
/// for every symbol whose name starts with `prefix`, records
/// `(name-without-prefix, ObjectSymbol::size())`.
///
/// The pattern used by the `nros` crate is:
///
/// ```ignore
/// #[used]
/// #[unsafe(no_mangle)]
/// pub static __NROS_SIZE_PUBLISHER: [u8; size_of::<RmwPublisher>()] = [0; _];
/// ```
///
/// Calling `extract_sizes(&rlib, "__NROS_SIZE_")` returns `{ "PUBLISHER" → N, ... }`.
pub fn extract_sizes(rlib: &Path, prefix: &str) -> Result<HashMap<String, u64>, Error> {
    extract_sizes_with(rlib, prefix, extract_sizes_via_llvm_nm)
}

/// [`extract_sizes`] with the bitcode reader passed in, so a test can supply
/// one that fails without touching the process environment.
fn extract_sizes_with(
    rlib: &Path,
    prefix: &str,
    read_bitcode: impl FnOnce(&Path) -> Result<HashMap<String, u64>, Error>,
) -> Result<HashMap<String, u64>, Error> {
    let data = std::fs::read(rlib)?;
    let archive = ArchiveFile::parse(&*data)?;
    let mut out: HashMap<String, u64> = HashMap::new();
    let mut saw_bitcode = false;

    for member in archive.members() {
        let member = member?;
        let name_bytes = member.name();
        // Skip rmeta and non-object members. The rustc metadata lands in
        // `lib.rmeta`; some toolchains also include a `__.SYMDEF` bookkeeping
        // member. Anything that isn't a recognised object file is silently
        // skipped. GNU `ar` terminates member names with `/`, so the rmeta
        // member can arrive as `lib.rmeta/` — strip a trailing slash before
        // matching (234.4) so the skip actually fires.
        let bare_name = name_bytes.strip_suffix(b"/").unwrap_or(name_bytes);
        if bare_name == b"lib.rmeta" || bare_name.starts_with(b"__.SYMDEF") {
            continue;
        }

        let member_data = member.data(&*data)?;
        let object = match ObjectFile::parse(member_data) {
            Ok(o) => o,
            Err(_) => {
                // Fat LTO makes rustc emit LLVM bitcode instead of ELF/COFF
                // objects, in one of two wire forms `object` can't read:
                //   - raw bitcode, magic `BC\xC0\xDE` (`0x4243C0DE`);
                //   - the Darwin "bitcode wrapper", magic `0x0B17C0DE` stored
                //     little-endian as `\xDE\xC0\x17\x0B` (macOS hosts — 234.4).
                // Flag either for the v0-name fallback below.
                if member_data.starts_with(b"BC\xC0\xDE")
                    || member_data.starts_with(b"\xDE\xC0\x17\x0B")
                {
                    saw_bitcode = true;
                }
                continue;
            }
        };

        for symbol in object.symbols() {
            if !symbol.is_definition() {
                continue;
            }
            let Ok(name) = symbol.name() else { continue };
            if let Some(rest) = name.strip_prefix(prefix) {
                // Several object members may define weak copies of the same
                // static; keep the first non-zero size observed.
                let size = symbol.size();
                if size == 0 {
                    continue;
                }
                out.entry(rest.to_string()).or_insert(size);
            }
        }
    }

    // Phase 77.25: if nothing came out of the ELF path and the rlib
    // contains bitcode members, fall back to rustc's bundled `llvm-nm`
    // which *can* read bitcode symbol names. The nros sizes module
    // emits `__nros_size_NAME<const N: usize>` monomorphisations —
    // their v0-mangled symbol names contain both the NAME and the
    // const-generic value N (the `size_of::<T>()` result). A single
    // regex captures `NAME` and `N` from the demangled output.
    if out.is_empty() && saw_bitcode {
        // Issue 2064 — an unreadable bitcode rlib is an ERROR, never an empty
        // map: callers read a missing size as 0, emit one-word opaque buffers,
        // and the real cause (no `llvm-nm`) surfaced only as six E0080s about
        // the header being too small.
        return read_bitcode(rlib).map_err(|e| {
            Error::CargoMetadata(format!(
                "{} holds LLVM bitcode (a fat-LTO build) and its sizes could not \
                 be read without rustc's `llvm-nm` (`rustup component add \
                 llvm-tools`): {e}",
                rlib.display()
            ))
        });
    }

    Ok(out)
}

/// Phase 77.25: bitcode-aware extraction via `rustc`-bundled `llvm-nm`.
///
/// Invokes `$(rustc --print sysroot)/lib/rustlib/$TRIPLE/bin/llvm-nm
/// --demangle` against the rlib, then regex-matches lines like
/// nros::sizes::rmw_sizes::__nros_size_PUBLISHER_SIZE::<48> — the
/// capture groups are the NAME and the const-generic SIZE value.
/// Fails when `llvm-nm` is absent or errors; `extract_sizes` turns that into
/// an error naming the component (issue 2064), never an empty map.
fn extract_sizes_via_llvm_nm(rlib: &Path) -> Result<HashMap<String, u64>, Error> {
    let sysroot = rustc_sysroot()?;
    let triple = rustc_host_triple()?;
    let exe_suffix = if cfg!(windows) { ".exe" } else { "" };
    let llvm_nm = sysroot
        .join("lib/rustlib")
        .join(&triple)
        .join("bin")
        .join(format!("llvm-nm{exe_suffix}"));
    if !llvm_nm.exists() {
        return Err(Error::CargoMetadata(format!(
            "llvm-nm not found at {}",
            llvm_nm.display()
        )));
    }

    let output = Command::new(&llvm_nm)
        .arg("--demangle")
        .arg(rlib)
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    if !output.status.success() {
        return Err(Error::CargoMetadata(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);

    // Match `::__nros_size_<NAME>::<<SIZE>>` near the end of a line.
    // Example: "nros::sizes::rmw_sizes::__nros_size_PUBLISHER_SIZE::<48>"
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some(marker_idx) = line.find("::__nros_size_") else {
            continue;
        };
        let after = &line[marker_idx + "::__nros_size_".len()..];
        // `after` now looks like "PUBLISHER_SIZE::<48>"
        let Some((name, tail)) = after.split_once("::<") else {
            continue;
        };
        let Some(num_str) = tail.strip_suffix('>') else {
            continue;
        };
        let Ok(size) = num_str.trim().parse::<u64>() else {
            continue;
        };
        out.entry(name.to_string()).or_insert(size);
    }
    Ok(out)
}

fn rustc_sysroot() -> Result<PathBuf, Error> {
    let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--print", "sysroot"])
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    if !output.status.success() {
        return Err(Error::CargoMetadata(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim(),
    ))
}

/// Resolve the rustc *host* triple (the triple of the toolchain itself).
///
/// `llvm-nm` is bundled at `<sysroot>/lib/rustlib/<host>/bin/`; cross-target
/// directories don't carry the host tools, so this must return the host
/// triple, not the build's `TARGET`. Phase 118.E fixes the prior behavior
/// which preferred `TARGET` and broke on cross-builds.
fn rustc_host_triple() -> Result<String, Error> {
    let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("-vV")
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if let Some(rest) = line.strip_prefix("host: ") {
            return Ok(rest.trim().to_string());
        }
    }
    // Last-resort fallback: cargo's `HOST` env (set in build scripts).
    if let Ok(t) = env::var("HOST") {
        return Ok(t);
    }
    Err(Error::CargoMetadata(
        "could not determine rustc host triple".into(),
    ))
}

/// Resolve the workspace target directory for the filesystem-fallback path.
///
/// Order: `CARGO_TARGET_DIR` env override → walk `OUT_DIR` for the
/// `<target>/[triple]/<profile>/build/` ancestor → `cargo metadata`.
/// The real target *profile directory* name (e.g. `nros-fast-release`),
/// derived from `OUT_DIR`. Issue 0111: the `PROFILE` env var only ever reports
/// `debug`/`release`, so it cannot name a custom profile's artifact dir.
/// `OUT_DIR` is `<target>/<triple>?/<profile-dir>/build/<pkg>-<hash>/out`, so
/// the path component immediately before `build` is the profile dir. Returns
/// `None` when `OUT_DIR` is unset or has no `build` ancestor.
fn profile_dir_name() -> Option<String> {
    let out = PathBuf::from(env::var("OUT_DIR").ok()?);
    let mut p = out.as_path();
    while let Some(parent) = p.parent() {
        if parent.file_name().and_then(|s| s.to_str()) == Some("build") {
            return parent
                .parent()
                .and_then(|d| d.file_name())
                .and_then(|s| s.to_str())
                .map(String::from);
        }
        p = parent;
    }
    None
}

/// The `--config` value that turns LTO off for the probe's own build of the
/// profile whose artifacts land in `profile_dir` (issue 2064).
///
/// A target dir is named after its profile except `dev`, whose dir is `debug`.
/// `--config` values that keep the probe's own build small: no debuginfo (for
/// the probed graph and for its build scripts and proc-macros) and no
/// incremental state. Neither changes a size the probe reads (issue #6178).
fn probe_lean_configs(profile_dir: &str) -> [String; 3] {
    let profile = match profile_dir {
        "debug" => "dev",
        other => other,
    };
    [
        format!("profile.{profile}.debug=false"),
        format!("profile.{profile}.build-override.debug=false"),
        format!("profile.{profile}.incremental=false"),
    ]
}

fn probe_lto_off_config(profile_dir: &str) -> String {
    let profile = match profile_dir {
        "debug" => "dev",
        other => other,
    };
    format!("profile.{profile}.lto=\"off\"")
}

/// The cargo target dir an `OUT_DIR` lives in, or `None` if it has no
/// `<profile>/build/` ancestor.
///
/// `OUT_DIR` is `<target-dir>/[<triple>/]<profile>/build/<pkg>-<hash>/out`, and
/// the `<triple>` level is present only for a `--target` build. So the
/// component above the profile dir is EITHER the target dir or a triple dir,
/// and this has to tell which.
///
/// Issue 1383: it used to ask whether that component's name contained a `-`.
/// A target dir is allowed a hyphen too, and `nros_scoped_target_dir <x>`
/// (`scripts/build/cargo.sh`, issue 0400) ALWAYS produces one
/// (`target-param-services`), so such a dir read as a triple and its PARENT
/// came back — a header mirror landed in the repo root.
///
/// The decision is now by identity: cargo names the triple dir after the very
/// value it hands the build script as `TARGET` (measured on cargo 1.98.1: a
/// builtin triple gives `x86_64-unknown-linux-gnu/` with
/// `TARGET=x86_64-unknown-linux-gnu`; a `--target ./my-custom.json` gives
/// `my-custom/` with `TARGET=my-custom`). A host build without `--target`
/// still has `TARGET` set to the host triple but no triple dir, and the
/// component then is the target dir, whose name is not the triple.
///
/// NOT `CACHEDIR.TAG`, which the issue proposed: cargo 1.98.1 writes one at
/// the target-dir root AND inside every `<triple>/` dir, so its presence
/// answers nothing — and a target dir created by an older cargo (this repo's
/// own `target/`) has none at its root at all.
///
/// `target = None` (not running under cargo) means no triple is recognised.
fn target_dir_from_out_dir(out_dir: &Path, target: Option<&str>) -> Option<PathBuf> {
    // A JSON spec path names its dir by file stem; tolerate either spelling.
    let triple = target.map(|t| {
        if t.ends_with(".json") {
            Path::new(t)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(t)
        } else {
            t
        }
    });
    let build = out_dir
        .ancestors()
        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some("build"))?;
    let profile_dir = build.parent()?;
    let above = profile_dir.parent()?;
    let is_triple_dir =
        triple.is_some_and(|t| above.file_name().and_then(|s| s.to_str()) == Some(t));
    if is_triple_dir {
        above.parent().map(Path::to_path_buf)
    } else {
        Some(above.to_path_buf())
    }
}

pub fn cargo_target_dir() -> Result<PathBuf, Error> {
    if let Ok(dir) = env::var("CARGO_TARGET_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }

    if let Ok(out) = env::var("OUT_DIR")
        && let Some(dir) =
            target_dir_from_out_dir(Path::new(&out), env::var("TARGET").ok().as_deref())
    {
        return Ok(dir);
    }

    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| Error::MalformedMetadata("CARGO_MANIFEST_DIR"))?;
    let output = nested_cargo()
        .arg("metadata")
        .arg("--format-version=1")
        .arg("--no-deps")
        .current_dir(&manifest_dir)
        .output()
        .map_err(|e| Error::CargoMetadata(e.to_string()))?;
    if !output.status.success() {
        return Err(Error::CargoMetadata(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| Error::CargoMetadata(format!("invalid JSON: {e}")))?;
    meta.get("target_directory")
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
        .ok_or(Error::MalformedMetadata("target_directory"))
}

#[cfg(test)]
mod tests {

    /// A synthetic `cargo metadata` package list: `nros` with a `rosout`
    /// feature that reaches `nros-node`, a size-neutral `profile-mode` that
    /// reaches `nros-node` and `nros-rmw`, and a renamed-free dependency on
    /// each.
    fn unification_packages() -> Vec<serde_json::Value> {
        serde_json::from_str(
            r#"[
              {"name": "nros",
               "features": {"default": [], "alloc": ["nros-node/alloc"],
                            "rosout": ["nros-node/rosout"],
                            "profile-mode": ["nros-node/profile-mode", "nros-rmw/sync-spin"],
                            "safety-e2e": ["nros-rmw-cffi?/safety-e2e"],
                            "rmw-cffi": ["dep:nros-rmw-cffi"]},
               "dependencies": [
                 {"name": "nros-node", "kind": null, "rename": null,
                  "features": ["param-store"], "uses_default_features": false},
                 {"name": "nros-rmw", "kind": null, "rename": null,
                  "features": [], "uses_default_features": false},
                 {"name": "nros-rmw-cffi", "kind": null, "rename": null,
                  "features": [], "uses_default_features": false, "optional": true},
                 {"name": "nros-test-only", "kind": "dev", "rename": null,
                  "features": [], "uses_default_features": true}]},
              {"name": "nros-node",
               "features": {"default": ["alloc"], "alloc": [], "rosout": ["nros-log/rosout"],
                            "profile-mode": [], "param-store": [], "trace_ring": []},
               "dependencies": []},
              {"name": "nros-rmw",
               "features": {"default": [], "sync-spin": [], "safety-e2e": []},
               "dependencies": []},
              {"name": "nros-rmw-cffi",
               "features": {"default": [], "safety-e2e": []},
               "dependencies": []}
            ]"#,
        )
        .unwrap()
    }

    /// A build with no foreign unification forwards nothing extra, so its
    /// probe key does not move.
    #[test]
    fn unified_features_the_caller_explains_add_nothing() {
        let own = vec!["alloc".to_string(), "rosout".to_string()];
        let unified = "alloc,rosout,nros-node/alloc,nros-node/param_store,nros-node/rosout";
        assert!(foreign_features(unified, &unification_packages(), "nros", &own).is_empty());
    }

    /// The case that broke `nros-c`: another graph member turned `rosout` on in `nros` (and
    /// with it in `nros-node`), which the caller's own features never named.
    #[test]
    fn a_feature_another_crate_unified_on_the_probed_crate_is_forwarded() {
        let own = vec!["alloc".to_string()];
        let unified = "alloc,rosout,nros-node/alloc,nros-node/param_store,nros-node/rosout";
        assert_eq!(
            foreign_features(unified, &unification_packages(), "nros", &own),
            vec!["nros-node/rosout".to_string(), "rosout".to_string()]
        );
    }

    /// A dependency's feature arrives in `CARGO_FEATURE_*` spelling and goes
    /// out in the declared one, under the dependency's key.
    #[test]
    fn a_dependency_feature_is_forwarded_in_its_declared_spelling() {
        let unified = "nros-node/trace_ring,nros-rmw-cffi/safety_e2e";
        assert_eq!(
            foreign_features(unified, &unification_packages(), "nros", &[]),
            vec![
                "nros-node/trace_ring".to_string(),
                "nros-rmw-cffi/safety-e2e".to_string()
            ]
        );
    }

    /// What a size-neutral feature turns on stays explained after the probe
    /// drops the feature itself, so the twin keeps sharing a probe key.
    #[test]
    fn a_size_neutral_features_implications_stay_explained() {
        let own = vec!["profile-mode".to_string()];
        let unified = "profile_mode,nros-node/profile_mode,nros-rmw/sync_spin";
        assert!(foreign_features(unified, &unification_packages(), "nros", &own).is_empty());
    }

    /// An implicit optional-dependency feature, or any name the crate does not
    /// declare, cannot be passed to `--features` and is not forwarded.
    #[test]
    fn an_undeclared_unified_name_is_not_forwarded() {
        let unified = "nros_rmw_cffi,nros-node/not_a_feature,elsewhere/thing";
        assert!(foreign_features(unified, &unification_packages(), "nros", &[]).is_empty());
    }

    /// Every path dependency of `nros` that declares features publishes them,
    /// and `nros` passes them on, or a feature some other crate unified on it
    /// reaches the linked layout and not the probe.
    #[test]
    fn every_featureful_dependency_of_nros_publishes_its_features() {
        let api = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/nros");
        let manifest: toml::Table = std::fs::read_to_string(api.join("Cargo.toml"))
            .unwrap()
            .parse()
            .unwrap();
        let nros_links = manifest["package"].get("links").and_then(|l| l.as_str());
        assert_eq!(
            nros_links,
            Some("nros"),
            "`nros` must declare links = \"nros\""
        );
        let nros_build = std::fs::read_to_string(api.join("build.rs")).unwrap();
        assert!(
            nros_build.contains("cargo:probe_features="),
            "nros/build.rs must publish `probe_features`"
        );
        let mut problems = Vec::new();
        for (name, dep) in manifest["dependencies"].as_table().unwrap() {
            let Some(path) = dep.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            let dir = api.join(path);
            let dep_manifest: toml::Table = std::fs::read_to_string(dir.join("Cargo.toml"))
                .unwrap()
                .parse()
                .unwrap();
            let featureful = dep_manifest
                .get("features")
                .and_then(|f| f.as_table())
                .is_some_and(|f| f.keys().any(|k| k != "default"));
            if !featureful {
                continue;
            }
            let want = name.replace('-', "_");
            let links = dep_manifest["package"]
                .get("links")
                .and_then(|l| l.as_str());
            if links != Some(want.as_str()) {
                problems.push(format!("{name}: links = {links:?}, want \"{want}\""));
            }
            let build = std::fs::read_to_string(dir.join("build.rs")).unwrap_or_default();
            if !build.contains("cargo:features=") {
                problems.push(format!("{name}: build.rs does not publish `features`"));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// Issue 2962 -- the single-core cfg reaches the nested probe only on a
    /// target without CAS, and only when the build script's target facts say so.
    #[test]
    fn only_a_cas_less_target_gets_the_probe_backend() {
        assert_eq!(
            no_cas_probe_rustflags("x86_64-unknown-linux-gnu", true, Some("8,16,32,64,ptr")),
            None
        );
        assert_eq!(
            no_cas_probe_rustflags("thumbv7m-none-eabi", true, Some("8,16,32,ptr")),
            None
        );
        // Not a build script: no target facts, so nothing is assumed.
        assert_eq!(
            no_cas_probe_rustflags("thumbv6m-none-eabi", false, None),
            None
        );
        // thumbv6m, measured: rustc reports no `target_has_atomic`, so cargo
        // leaves the variable unset.
        let got = no_cas_probe_rustflags("thumbv6m-none-eabi", true, None).unwrap();
        assert!(
            got.starts_with("target.thumbv6m-none-eabi.rustflags="),
            "{got}"
        );
        assert!(
            got.contains("portable_atomic_unsafe_assume_single_core"),
            "{got}"
        );
        assert!(
            no_cas_probe_rustflags("riscv32imc-unknown-none-elf", true, Some("8,16,32")).is_some()
        );
    }

    use super::*;

    /// #7634 -- the probe directory's lock excludes a second holder: two
    /// threads in one directory never hold it at once, so a prober's locate
    /// and read are never split by another prober's nested build.
    #[cfg(unix)]
    #[test]
    fn the_probe_dir_lock_excludes_a_second_holder() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let dir = std::env::temp_dir().join(format!(
            "nros-probe-lock-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let inside = Arc::new(AtomicUsize::new(0));
        let overlapped = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (dir, inside, overlapped) = (dir.clone(), inside.clone(), overlapped.clone());
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        let lock = ProbeDirLock::acquire(&dir);
                        assert!(lock._file.is_some(), "a lockfile in a writable dir");
                        if inside.fetch_add(1, Ordering::SeqCst) != 0 {
                            overlapped.fetch_add(1, Ordering::SeqCst);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        inside.fetch_sub(1, Ordering::SeqCst);
                        drop(lock);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(overlapped.load(Ordering::SeqCst), 0, "two holders at once");
    }

    /// Each test mutates process-global env state, so they share a mutex to
    /// avoid clobbering each other under `cargo test`'s default parallelism.
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// issue #6178 — the probe's own build emits no debuginfo (build scripts
    /// and proc-macros included) and keeps no incremental state, for the
    /// profile it builds. Measured: a host rmw-cffi probe 314 -> 172 MiB, its
    /// 28 size markers and nros-c's generated sizes byte-identical.
    #[test]
    fn probe_build_drops_debuginfo_for_its_profile() {
        assert_eq!(
            probe_lean_configs("debug"),
            [
                "profile.dev.debug=false",
                "profile.dev.build-override.debug=false",
                "profile.dev.incremental=false",
            ]
        );
        assert_eq!(
            probe_lean_configs("nros-relwithdebinfo")[0],
            "profile.nros-relwithdebinfo.debug=false"
        );
    }

    /// issue 2064 — the probe's own build turns LTO off for the profile it
    /// builds, and a `debug` dir is the `dev` profile.
    #[test]
    fn probe_build_turns_lto_off_for_its_profile() {
        assert_eq!(probe_lto_off_config("debug"), "profile.dev.lto=\"off\"");
        assert_eq!(
            probe_lto_off_config("nros-minsizerel"),
            "profile.nros-minsizerel.lto=\"off\""
        );
    }

    /// issue 2064 — a bitcode rlib whose sizes cannot be read is an ERROR that
    /// names `llvm-tools`, not an empty map a caller reads as size 0.
    #[test]
    fn unreadable_bitcode_rlib_is_an_error_not_an_empty_map() {
        let dir = std::env::temp_dir().join(format!("nros-sizes-2064-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rlib = dir.join("libfake.rlib");
        let member: &[u8] = b"BC\xC0\xDE\x00\x00\x00\x00";
        let mut ar = b"!<arch>\n".to_vec();
        ar.extend_from_slice(
            format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                "x.o/",
                0,
                0,
                0,
                644,
                member.len()
            )
            .as_bytes(),
        );
        ar.extend_from_slice(member);
        std::fs::write(&rlib, &ar).unwrap();
        let got = extract_sizes_with(&rlib, "__NROS_SIZE_", |_| {
            Err(Error::CargoMetadata("llvm-nm not found".into()))
        });
        let _ = std::fs::remove_dir_all(&dir);
        let err = got.expect_err("an unreadable bitcode rlib must not read as no sizes");
        assert!(err.to_string().contains("llvm-tools"), "{err}");
    }

    /// issue 1765 — a probe-only feature reaches the nested build and its key,
    /// and a feature the caller already forwards is not listed twice.
    #[test]
    fn probe_only_features_join_the_forwarded_set_and_the_key() {
        let base = vec!["std".to_string(), "rmw-cffi".to_string()];
        let with = with_probe_features(base.clone(), &["ffi-size-markers"]);
        assert_eq!(with, ["ffi-size-markers", "rmw-cffi", "std"]);
        assert_ne!(
            probe_key("thumbv7m-none-eabi", &with),
            probe_key("thumbv7m-none-eabi", &base),
            "a marked probe must not share a dir with an unmarked one"
        );
        let again = with_probe_features(with.clone(), &["ffi-size-markers"]);
        assert_eq!(again, with);
        assert_eq!(with_probe_features(base.clone(), &[]), {
            let mut b = base;
            b.sort();
            b
        });
    }

    /// Issue 2840 -- a size-neutral feature neither keys the probe nor reaches
    /// its nested build, so a profile-mode image shares its plain twin's probe.
    /// The negative control: a feature not on the list still splits the key.
    #[test]
    fn a_size_neutral_feature_shares_its_twins_probe() {
        let plain = vec!["metadata-mode".to_string(), "rmw-cffi".to_string()];
        let mut profiled = plain.clone();
        profiled.push("profile-mode".to_string());
        let plain = with_probe_features(plain, &["ffi-size-markers"]);
        let profiled = with_probe_features(profiled, &["ffi-size-markers"]);
        assert_eq!(
            profiled, plain,
            "profile-mode must not reach the nested build"
        );
        assert_eq!(
            probe_key("x86_64-unknown-linux-gnu", &profiled),
            probe_key("x86_64-unknown-linux-gnu", &plain)
        );
        let mut other = plain.clone();
        other.push("lifecycle-services".to_string());
        let other = with_probe_features(other, &[]);
        assert_ne!(
            probe_key("x86_64-unknown-linux-gnu", &other),
            probe_key("x86_64-unknown-linux-gnu", &plain),
            "a feature not measured neutral still keys the probe"
        );
    }

    /// The backstop restores byte-for-byte, and says nothing when the file did
    /// not move.
    #[test]
    fn workspace_lock_guard_restores_only_a_moved_file() {
        let dir = std::env::temp_dir().join(format!("nros-1307-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("Cargo.lock");
        std::fs::write(&lock, b"original\n").unwrap();

        let guard = WorkspaceLockGuard {
            path: Some(lock.clone()),
            bytes: std::fs::read(&lock).unwrap(),
        };
        std::fs::write(&lock, b"original\n[[patch.unused]]\n").unwrap();
        guard.restore_if_moved();
        assert_eq!(std::fs::read(&lock).unwrap(), b"original\n");

        // Idempotent: a second restore of an unmoved file writes nothing new.
        guard.restore_if_moved();
        assert_eq!(std::fs::read(&lock).unwrap(), b"original\n");
        // And no temp file is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "Cargo.lock")
            .collect();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// issue 0665 — the WIRING, not just the parser. Removing the `extra`
    /// merge must fail a test; the first version of this fix only exercised
    /// `features_enabled_on_dep` directly, so deleting its call site left
    /// everything green.
    #[test]
    fn merge_keeps_dep_features_the_caller_enables_under_another_name() {
        let declared: std::collections::HashSet<String> = ["std", "env", "alloc"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let got = merge_forwarded(vec!["std".to_string()], vec!["env".to_string()], &declared);
        assert_eq!(got, vec!["env".to_string(), "std".to_string()]);

        // Undeclared names are dropped — `cargo build --features <unknown>` errors.
        let got = merge_forwarded(
            vec!["std".to_string()],
            vec!["never-declared".to_string()],
            &declared,
        );
        assert_eq!(got, vec!["std".to_string()]);
    }

    /// issue 0665 — a WRAPPED feature array must be read like any other.
    ///
    /// The first parser took one line per feature. `nros-c`'s `std` is one line,
    /// so the fix worked for the crate that reported the bug; `nros-cpp`'s is
    /// wrapped, so for its sibling the fix did nothing at all — and `nros-cpp`
    /// forwards `nros/env` + `nros-node/env` from that wrapped array and carries
    /// the same `CPP_EXECUTOR_OPAQUE_U64S` assert. The shape below is
    /// `nros-cpp`'s, comments and all.
    #[test]
    fn a_wrapped_feature_array_is_read_like_a_single_line_one() {
        let _guard = env_lock();
        let dir = std::env::temp_dir().join(format!("nros-probe-wrap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"caller\"\n\n[features]\n\
             default = [\"panic-spin\"]\n\
             std = [\n\
             \x20   \"alloc\",\n\
             \x20   # phase-359 W10 — `env` rides with `std` HERE, and only here.\n\
             \x20   #\n\
             \x20   # A paragraph of prose INSIDE the array, as the real one has.\n\
             \x20   \"nros/env\",\n\
             \x20   \"nros-node/env\",\n\
             \x20   \"nros/std\",\n\
             ]\n\
             alloc = [\"nros/alloc\"]\n\
             unused = [\n    \"nros/never-forwarded\",\n]\n",
        )
        .unwrap();

        unsafe {
            std::env::set_var("CARGO_FEATURE_STD", "1");
            std::env::remove_var("CARGO_FEATURE_ALLOC");
            std::env::remove_var("CARGO_FEATURE_UNUSED");
        }
        let got = features_enabled_on_dep(dir.to_str().unwrap(), "nros").unwrap();
        unsafe { std::env::remove_var("CARGO_FEATURE_STD") };
        std::fs::remove_dir_all(&dir).ok();

        assert!(
            got.contains(&"env".to_string()),
            "`nros/env` sits on its own line inside a wrapped array — got {got:?}"
        );
        assert!(got.contains(&"std".to_string()), "got {got:?}");
        assert!(
            !got.contains(&"never-forwarded".to_string()),
            "an INACTIVE feature's wrapped array must not be read either — got {got:?}"
        );
    }

    /// issue 0665 — a caller feature that enables another of the caller's OWN
    /// features, which is what enables the `dep/<feat>` entry.
    ///
    /// This is `nros-c`'s shape after phase-359 W10 rewrote
    /// `std = ["alloc", "nros/env", ...]` into `std = ["alloc", "env", ...]`
    /// with `env = ["nros/env", ...]` beside it. Cargo unifies features
    /// transitively, so the two spellings enable exactly the same set; a
    /// one-level walk reads the first as forwarding `nros/env` and the second as
    /// forwarding nothing, and the probe silently went back to measuring an
    /// env-less `ExecutorInlineStorage` — 16 bytes short, this issue's own
    /// regression, reintroduced by a refactor the gate could not see.
    #[test]
    fn a_feature_reached_through_another_of_the_callers_own_features_is_forwarded() {
        let _guard = env_lock();
        let dir = std::env::temp_dir().join(format!("nros-probe-indirect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"caller\"\n\n[features]\n\
             env = [\"nros/env\", \"nros-node/env\"]\n\
             std = [\"alloc\", \"env\", \"nros/std\"]\n\
             alloc = [\"nros/alloc\"]\n\
             unused = [\"never = [\", \"nros/never-forwarded\"]\n",
        )
        .unwrap();

        unsafe {
            std::env::set_var("CARGO_FEATURE_STD", "1");
            std::env::remove_var("CARGO_FEATURE_ALLOC");
            std::env::remove_var("CARGO_FEATURE_UNUSED");
        }
        let got = features_enabled_on_dep(dir.to_str().unwrap(), "nros").unwrap();
        unsafe { std::env::remove_var("CARGO_FEATURE_STD") };
        std::fs::remove_dir_all(&dir).ok();

        assert!(
            got.contains(&"env".to_string()),
            "`std` enables the caller's own `env`, which enables `nros/env` — got {got:?}"
        );
        assert!(got.contains(&"std".to_string()), "got {got:?}");
        assert!(
            got.contains(&"alloc".to_string()),
            "`std` enables `alloc`, which enables `nros/alloc` — got {got:?}"
        );
        assert!(
            !got.contains(&"never-forwarded".to_string()),
            "an INACTIVE feature must not be reached — got {got:?}"
        );
    }

    /// issue 0665 — the same rule against the REAL manifests, not a fixture.
    ///
    /// The two crates that carry an `*_EXECUTOR_OPAQUE_U64S` assert both forward
    /// `nros/env` from their own `env` (it rode their `std` until phase-359 W10
    /// stage C deleted that feature). A
    /// synthetic fixture cannot notice when somebody reformats a manifest or
    /// adds a forward; reading the files can. If this test ever has to be
    /// relaxed, the parser is wrong — not the manifest.
    #[test]
    fn the_real_c_and_cpp_manifests_forward_env_to_the_probed_facade() {
        let _guard = env_lock();
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root above packages/tooling/nros-sizes-build");

        unsafe {
            std::env::set_var("CARGO_FEATURE_ENV", "1");
            std::env::set_var("CARGO_FEATURE_ALLOC", "1");
        }
        let mut results = Vec::new();
        for krate in ["nros-c", "nros-cpp"] {
            let dir = repo.join("packages/api").join(krate);
            if !dir.join("Cargo.toml").is_file() {
                continue;
            }
            let got = features_enabled_on_dep(dir.to_str().unwrap(), "nros").unwrap_or_default();
            results.push((krate, got));
        }
        unsafe {
            std::env::remove_var("CARGO_FEATURE_ENV");
            std::env::remove_var("CARGO_FEATURE_ALLOC");
        }

        assert_eq!(
            results.len(),
            2,
            "both API crates must be present: {results:?}"
        );
        for (krate, got) in results {
            assert!(
                got.contains(&"env".to_string()),
                "{krate}: `env` forwards `nros/env`, so the probe must build the \
                 facade WITH it — otherwise `ExecutorInlineStorage` is measured 16 \
                 bytes short and the emitted opaque size with it (issue 0665). \
                 got {got:?}"
            );
        }
    }

    /// issue 0665 — a caller feature that enables a DIFFERENTLY-NAMED feature of
    /// the probed crate must be forwarded. `nros-c`'s `std` enables `nros/env`,
    /// and name-intersection alone forwarded only `std`, so the probe measured
    /// an env-less `ExecutorInlineStorage`: 16 bytes short of the linked one,
    /// and `EXECUTOR_OPAQUE_U64S` short with it.
    #[test]
    fn dep_features_enabled_by_an_active_caller_feature_are_collected() {
        let _guard = env_lock();
        let dir = std::env::temp_dir().join(format!("nros-probe-feat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"caller\"\n\n[features]\n\
             std = [\"alloc\", \"nros/std\", \"nros/env\", \"nros-node/std\"]\n\
             alloc = [\"nros/alloc\"]\n\
             unused = [\"nros/never-forwarded\"]\n",
        )
        .unwrap();

        // Only `std` is active, so the `alloc` and `unused` rows must not be read.
        unsafe {
            std::env::set_var("CARGO_FEATURE_STD", "1");
            std::env::remove_var("CARGO_FEATURE_ALLOC");
            std::env::remove_var("CARGO_FEATURE_UNUSED");
        }
        let got = features_enabled_on_dep(dir.to_str().unwrap(), "nros").unwrap();
        unsafe { std::env::remove_var("CARGO_FEATURE_STD") };
        std::fs::remove_dir_all(&dir).ok();

        assert!(got.contains(&"std".to_string()), "got {got:?}");
        assert!(
            got.contains(&"env".to_string()),
            "the whole point: `env` is enabled BY `std` under another name — got {got:?}"
        );
        assert!(
            !got.contains(&"never-forwarded".to_string()),
            "an inactive caller feature's row must not be read — got {got:?}"
        );
    }

    /// Clear every knob the key reads, so a test states its own inputs rather
    /// than inheriting the developer's shell. Returns what was removed.
    fn clear_knob_env() -> Vec<(String, String)> {
        let prior: Vec<(String, String)> = env::vars()
            .filter(|(k, _)| k.starts_with("NROS_") || k == "DOTCONFIG")
            .collect();
        for (k, _) in &prior {
            unsafe { env::remove_var(k) }
        }
        prior
    }

    fn restore_knob_env(prior: Vec<(String, String)>) {
        for (k, _) in env::vars().filter(|(k, _)| k.starts_with("NROS_") || k == "DOTCONFIG") {
            unsafe { env::remove_var(&k) }
        }
        for (k, v) in prior {
            unsafe { env::set_var(k, v) }
        }
    }

    /// Issue 0563 / phase-400 W5 — both depfile layouts, and the absent case.
    ///
    /// The bug this pins was a lookup that tried ONE of the two spellings. It
    /// found the depfile for an uplifted rlib and missed it for the `deps/` copy,
    /// so the same crate's watch list was complete in some builds and EMPTY in
    /// others — silently, because the miss was an early `return`.
    #[test]
    fn probe_depfile_found_beside_and_uplifted() {
        let dir = std::env::temp_dir().join(format!("nros-0563-{}", std::process::id()));
        let deps = dir.join("release").join("deps");
        std::fs::create_dir_all(&deps).expect("tmp dirs");

        // 1. uplifted layout — depfile sits beside the artifact.
        let uplifted = dir.join("release").join("libnros.rlib");
        let uplifted_d = dir.join("release").join("libnros.d");
        std::fs::write(&uplifted, b"").unwrap();
        std::fs::write(&uplifted_d, b"x: y").unwrap();
        assert_eq!(
            probe_depfile(&uplifted).as_deref(),
            Some(uplifted_d.as_path())
        );

        // 2. `deps/` layout — cargo writes NO depfile here; it belongs to the
        //    uplifted sibling one directory up, named for the crate not the unit.
        let hashed = deps.join("libnros-0a605463647b4af3.rlib");
        std::fs::write(&hashed, b"").unwrap();
        assert!(
            !hashed.with_extension("d").exists(),
            "test premise: cargo does not write a depfile beside the deps/ copy"
        );
        assert_eq!(
            probe_depfile(&hashed).as_deref(),
            Some(uplifted_d.as_path()),
            "a deps/ rlib must resolve to the uplifted depfile — missing this is \
             what made the watch list empty in some builds"
        );

        // 3. genuinely absent -> None, so the caller can fail loudly rather than
        //    emit an empty watch list.
        std::fs::remove_file(&uplifted_d).unwrap();
        assert!(probe_depfile(&hashed).is_none());
        assert!(probe_depfile(&uplifted).is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Issue 0528, as a test rather than a memory.
    ///
    /// Two Zephyr leaves at the SAME (target, features) that disagree about
    /// `CONFIG_NROS_EXECUTOR_MAX_CBS` must not share a probe directory. They did,
    /// and the result was order-dependent corruption: whichever probed first
    /// wrote `EXECUTOR_SIZE` for its own MAX_CBS, and in one order the 16-CBS
    /// leaf then compiled against a constant sized for 4 and died on
    /// `EXECUTOR_OPAQUE_U64S too small`. It survived a clean rebuild of the
    /// failing leaf because the poisoned state was in the SHARED dir.
    ///
    /// This is the reproduction any narrowing of `knob_identity()` must keep
    /// passing (phase-353 W4).
    #[test]
    fn zephyr_dotconfig_sizing_knob_splits_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let dir = std::env::temp_dir().join(format!("nros-0528-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let four = dir.join("dotconfig-4");
        let sixteen = dir.join("dotconfig-16");
        // Only the MAX_CBS line differs; everything else is identical, so a
        // difference in the key can come from nothing else.
        std::fs::write(&four, "CONFIG_NROS_EXECUTOR_MAX_CBS=4\nCONFIG_OTHER=1\n").unwrap();
        std::fs::write(
            &sixteen,
            "CONFIG_NROS_EXECUTOR_MAX_CBS=16\nCONFIG_OTHER=1\n",
        )
        .unwrap();

        unsafe { env::set_var("DOTCONFIG", &four) }
        let key_4 = probe_key("thumbv7m-none-eabi", &["rmw-zenoh".to_string()]);
        unsafe { env::set_var("DOTCONFIG", &sixteen) }
        let key_16 = probe_key("thumbv7m-none-eabi", &["rmw-zenoh".to_string()]);

        assert_ne!(
            key_4, key_16,
            "a 4-CBS and a 16-CBS Zephyr leaf landed on the SAME probe key — \
             issue 0528 is back, and it fails only in one build ORDER"
        );

        let _ = std::fs::remove_dir_all(&dir);
        restore_knob_env(prior);
    }

    /// The env route to the same knob (issue 0460: the crate resolves these from
    /// the env OR from `$DOTCONFIG`, so the key must watch both).
    #[test]
    fn env_sizing_knob_splits_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let bare = probe_key("x86_64-unknown-linux-gnu", &[]);
        unsafe { env::set_var("NROS_EXECUTOR_MAX_CBS", "16") }
        let with_knob = probe_key("x86_64-unknown-linux-gnu", &[]);
        assert_ne!(
            bare, with_knob,
            "setting NROS_EXECUTOR_MAX_CBS did not change the probe key"
        );

        restore_knob_env(prior);
    }

    /// phase-353 W4 — the narrowing, in the direction that saves disk.
    ///
    /// A knob argued in `KNOBS_THAT_CANNOT_CHANGE_A_SIZE` must NOT split the
    /// key, and must not split it at ANY value: the whole failure was that two
    /// checkouts, or one host's `/tmp` layout versus another's, produced
    /// different probe directories for byte-identical artifacts.
    #[test]
    fn path_plumbing_does_not_split_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let baseline = probe_key("x86_64-unknown-linux-gnu", &["rmw-zenoh".into()]);
        for (name, _reason) in KNOBS_THAT_CANNOT_CHANGE_A_SIZE {
            unsafe { env::set_var(name, "/some/where/entirely/different") }
            assert_eq!(
                baseline,
                probe_key("x86_64-unknown-linux-gnu", &["rmw-zenoh".into()]),
                "{name} split the probe key — it is argued to be plumbing that \
                 cannot change a size, so either the argument or this list is wrong"
            );
            unsafe { env::remove_var(name) }
        }

        restore_knob_env(prior);
    }

    /// The probe key with `NROS_SIZING_DESCRIPTOR` naming `p`. Callers hold
    /// `env_lock` and a cleared knob env.
    fn key_for_descriptor(p: &std::path::Path) -> String {
        unsafe { env::set_var("NROS_SIZING_DESCRIPTOR", p) }
        let k = probe_key("x86_64-unknown-linux-gnu", &[]);
        unsafe { env::remove_var("NROS_SIZING_DESCRIPTOR") }
        k
    }

    /// phase-543 — the gate harness's own variables and a copied-out leaf's
    /// descriptor path vary every run and must not split the key; a changed
    /// descriptor must.
    #[test]
    fn gate_plumbing_and_descriptor_paths_do_not_split_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();
        let base = probe_key("x86_64-unknown-linux-gnu", &[]);
        for (k, v) in [
            ("NROS_GATE_SKIP_LEDGER", "/tmp/nros-gate-skips-1234-x"),
            ("NROS_GATE_UNIT", "pure-c-workspace"),
            ("NROS_CHECK_SKIP_STRICT", "1"),
            ("NROS_KEEP_CACHES", "1"),
        ] {
            unsafe { env::set_var(k, v) }
            assert_eq!(
                base,
                probe_key("x86_64-unknown-linux-gnu", &[]),
                "{k} split the key"
            );
            unsafe { env::remove_var(k) }
        }
        let d = std::env::temp_dir().join(format!("nros-sizes-desc-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b, c) = (d.join("a.toml"), d.join("b.toml"), d.join("c.toml"));
        std::fs::write(&a, "[pools]\nx = 1\n").unwrap();
        std::fs::write(&b, "[pools]\nx = 1\n").unwrap();
        std::fs::write(&c, "[pools]\nx = 2\n").unwrap();
        let key_for = key_for_descriptor;
        assert_eq!(
            key_for(&a),
            key_for(&b),
            "the same descriptor at two paths split the key"
        );
        assert_ne!(
            key_for(&a),
            key_for(&c),
            "a changed descriptor did not split the key"
        );
        let _ = std::fs::remove_dir_all(&d);
        restore_knob_env(prior);
    }

    /// Issue 2838 -- two images whose descriptors differ only in `[meta] entry`
    /// share a probe; a descriptor that differs in a fact (an endpoint's topic,
    /// which the readers join on) still splits it.
    #[test]
    fn descriptors_differing_only_in_entry_share_the_probe_key() {
        use nros_sizing_descriptor::{
            Basis, Endpoint, EndpointKind, Image, SizingDescriptor, Status,
        };
        let _g = env_lock();
        let prior = clear_knob_env();
        let d = std::env::temp_dir().join(format!("nros-sizes-class-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let desc = |entry: &str, topic: &str| {
            let mut x = SizingDescriptor::new(entry, Status::Partial, Basis::Contract);
            x.endpoints.push(Endpoint::new(
                EndpointKind::Publisher,
                "std_msgs/msg/String",
                topic,
            ));
            x.image = Image::new(Some(1), Some(0), Some(1));
            nros_sizing_descriptor::render(&x)
        };
        let (talker, listener, other) = (
            d.join("talker.toml"),
            d.join("listener.toml"),
            d.join("other.toml"),
        );
        std::fs::write(&talker, desc("talker", "/chatter")).unwrap();
        std::fs::write(&listener, desc("listener", "/chatter")).unwrap();
        std::fs::write(&other, desc("talker", "/other")).unwrap();
        let key_for = key_for_descriptor;
        assert_ne!(
            std::fs::read(&talker).unwrap(),
            std::fs::read(&listener).unwrap(),
            "the two descriptors must differ in bytes, or this proves nothing"
        );
        assert_eq!(
            key_for(&talker),
            key_for(&listener),
            "the entry name split the probe key"
        );
        assert_ne!(
            key_for(&talker),
            key_for(&other),
            "a different topic did not split the probe key"
        );
        let _ = std::fs::remove_dir_all(&d);
        restore_knob_env(prior);
    }

    /// Issue 2838 -- the premise the class key rests on: nothing that reads a
    /// sizing descriptor at build time reads `[meta] entry`. Scans every Rust
    /// source in the trees whose crates a probe can compile; the descriptor
    /// crate itself is left out, because it writes and names the field.
    #[test]
    fn a_sizing_descriptor_reader_never_reads_the_entry_name() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args([
                "grep",
                "-n",
                "-E",
                r"meta\s*\.\s*entry\b",
                "--",
                "packages/*.rs",
            ])
            .output()
            .expect("run git grep");
        let hits: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| {
                !l.starts_with("packages/tooling/nros-sizing-descriptor/")
                    && !l.starts_with("packages/cli/")
                    && !l.starts_with("packages/tooling/nros-sizes-build/")
            })
            .map(str::to_owned)
            .collect();
        assert!(
            hits.is_empty(),
            "a build-time reader reads `[meta] entry`, so the probe may no longer \
             share across entry names (nros-sizes-build `descriptor_class_text`):\n{}",
            hits.join("\n")
        );
    }

    /// The other half, and the one that keeps issue 0528 shut: a knob NOT on the
    /// list still keys the probe, whatever it is. The default for an unknown
    /// knob stays "split", so forgetting to add a name to the list costs a
    /// wasted directory rather than corruption.
    #[test]
    fn an_unlisted_knob_still_splits_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let baseline = probe_key("x86_64-unknown-linux-gnu", &[]);
        unsafe { env::set_var("NROS_SOME_KNOB_INVENTED_BY_THIS_TEST", "7") }
        assert_ne!(
            baseline,
            probe_key("x86_64-unknown-linux-gnu", &[]),
            "an unknown NROS_* knob did not key the probe — that is issue 0528's \
             default and it must not depend on the knob being recognised"
        );
        unsafe { env::remove_var("NROS_SOME_KNOB_INVENTED_BY_THIS_TEST") }

        // And a REAL sizing knob, to state the case that actually broke.
        unsafe { env::set_var("NROS_EXECUTOR_ARENA_BYTES", "65536") }
        assert_ne!(
            baseline,
            probe_key("x86_64-unknown-linux-gnu", &[]),
            "NROS_EXECUTOR_ARENA_BYTES did not key the probe"
        );

        restore_knob_env(prior);
    }

    /// Every exclusion carries an argument, and none shadows a protected name.
    ///
    /// The list's whole claim is that each entry was argued. An empty reason is
    /// an exclusion nobody justified. And the four protected names each point at
    /// a FILE whose CONTENT carries sizing knobs, so excluding one — directly or
    /// via a prefix — is issue 0528 by a new route.
    #[test]
    fn every_excluded_knob_carries_an_argument() {
        const PROTECTED: &[&str] = &[
            "NROS_BOARD_TOML",
            "NROS_PLATFORMS_DIR",
            "NROS_MODEL_DIR",
            "NROS_HOME",
        ];

        for (name, reason) in KNOBS_THAT_CANNOT_CHANGE_A_SIZE {
            assert!(name.starts_with("NROS_"), "{name} is not an NROS_* name");
            assert!(reason.len() > 10, "{name} has no stated reason");
        }
        for (prefix, reason) in KNOB_PREFIXES_THAT_CANNOT_CHANGE_A_SIZE {
            assert!(
                prefix.starts_with("NROS_"),
                "{prefix} is not an NROS_* prefix"
            );
            assert!(reason.len() > 10, "{prefix} has no stated reason");
        }
        for p in PROTECTED {
            assert!(
                !knob_is_excluded(p),
                "{p} is excluded from the probe key, but it names a file whose \
                 CONTENT carries sizing knobs — that is issue 0528 by a new route"
            );
        }
    }

    /// The harvested orchestration names (issue 2840) never take a name the
    /// probe must key on: a protected file-pointer or a content-keyed knob.
    /// (That no registry knob is harvested is the generator's own self-test:
    /// the registry's env names are derived, so only its reader can list them.)
    #[test]
    fn harvested_orchestration_names_never_include_a_sizing_input() {
        const PROTECTED: &[&str] = &[
            "NROS_BOARD_TOML",
            "NROS_PLATFORMS_DIR",
            "NROS_MODEL_DIR",
            "NROS_HOME",
        ];
        for name in ORCHESTRATION_KNOBS {
            assert!(name.starts_with("NROS_"), "{name} is not an NROS_* name");
            assert!(!PROTECTED.contains(name), "{name} is protected");
            assert!(
                !KNOBS_KEYED_BY_CONTENT.contains(name),
                "{name} is keyed by content"
            );
        }
    }

    /// The names the 2026-11-24 census caught splitting the key per lane, per
    /// base commit and per runner (issue 2840) no longer split it.
    #[test]
    fn lane_and_runner_orchestration_does_not_split_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();
        let key = || probe_key("x86_64-unknown-linux-gnu", &["rmw-cffi".into()]);
        // `restore_knob_env` sets the environment's NROS_* names to exactly
        // the given set, so the test adds no unsafe site of its own.
        let only = |pairs: &[(&str, &str)]| {
            restore_knob_env(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
            )
        };

        let baseline = key();
        only(&[
            (
                "NROS_FIXTURE_FAILED_ROWS",
                "/runner/_temp/failed-rows-tier2-nightly.tsv",
            ),
            (
                "NROS_FIXTURE_COORDS",
                "/w/target/nextest/lane-coords-tier2-nightly.txt",
            ),
            (
                "NROS_SUBMODULE_PIN_BASELINE",
                "3be75ab40a081255f69848346368ba2a9f124f21",
            ),
            ("NROS_RUNNER_HOST", "118"),
            ("NROS_RUNNER_LABELS", "nros-qemu,nros-heavy,nros-host-118"),
            ("NROS_LANE_INCLUDED", "linux"),
            ("NROS_CENSUS_PREPASS", "done"),
        ]);
        let with_orchestration = key();
        // Negative control: a registry sizing knob still splits it.
        only(&[("NROS_EXECUTOR_MAX_CBS", "16")]);
        let with_sizing = key();
        restore_knob_env(prior);

        assert_eq!(
            baseline, with_orchestration,
            "a lane, runner or base-commit name split the probe key"
        );
        assert_ne!(
            baseline, with_sizing,
            "NROS_EXECUTOR_MAX_CBS did not key the probe"
        );
    }

    /// #6178 -- the tooling names a gate host's tree showed splitting probes that
    /// read the identical size table no longer split the key:
    /// `NROS_SKIP_BUDGET_SUBLANE` (harvested since Python assignments count),
    /// `NROS_SCCACHE_REAL` and `NROS_OFFLINE` (argued rows).
    #[test]
    fn gate_tooling_names_do_not_split_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();
        let key = || probe_key("x86_64-unknown-linux-gnu", &["rmw-cffi".into()]);
        let only = |pairs: &[(&str, &str)]| {
            restore_knob_env(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
            )
        };

        let baseline = key();
        only(&[
            ("NROS_SKIP_BUDGET_SUBLANE", "rmw-zenoh"),
            ("NROS_SCCACHE_REAL", "store/sccache/0.10.0/sccache"),
            ("NROS_OFFLINE", "1"),
        ]);
        let with_tooling = key();
        only(&[
            ("NROS_SKIP_BUDGET_SUBLANE", "rmw-xrce"),
            ("NROS_SCCACHE_REAL", ""),
        ]);
        let with_other_tooling = key();
        // Negative control: a registry sizing knob still splits it.
        only(&[("NROS_EXECUTOR_MAX_CBS", "16")]);
        let with_sizing = key();
        restore_knob_env(prior);

        assert_eq!(
            baseline, with_tooling,
            "a gate tooling name split the probe key"
        );
        assert_eq!(
            baseline, with_other_tooling,
            "a second value of a gate tooling name split the probe key"
        );
        assert_ne!(
            baseline, with_sizing,
            "NROS_EXECUTOR_MAX_CBS did not key the probe"
        );
    }

    /// The knobs the 2026-08-15 census caught splitting the key run-to-run.
    ///
    /// `NROS_BUILD_LOG_DIR` and `NROS_WS_RECORDS_FILE` carry a timestamp and a
    /// pid, so before this list every fixture build minted probe keys that could
    /// never be reused. That is what grew the directory to 110 sub-keys / 37 GB
    /// while one lane creates 25.
    #[test]
    fn run_scoped_orchestration_does_not_split_the_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let baseline = probe_key("x86_64-unknown-linux-gnu", &["rmw-cffi".into()]);
        let measured: &[(&str, &str)] = &[
            (
                "NROS_BUILD_LOG_DIR",
                "/repo/build/logs/20260815-111859-1157807-9133",
            ),
            ("NROS_BUILD_JOBS", "24"),
            (
                "NROS_WS_RECORDS_FILE",
                "/repo/build/ws-linux-20260815-112230-group-10.records",
            ),
            ("NROS_FIXTURE_ID", "c_mixed_workspace"),
            ("NROS_KIND_CARGO", "cargo"),
            ("NROS_KIND_ZENOHD", "zenohd"),
            ("NROS_JOBSERVER", "1"),
        ];
        for (name, value) in measured {
            unsafe { env::set_var(name, value) }
        }
        assert_eq!(
            baseline,
            probe_key("x86_64-unknown-linux-gnu", &["rmw-cffi".into()]),
            "run-scoped orchestration still splits the probe key — the directory \
             will keep growing one key per run"
        );
        for (name, _) in measured {
            unsafe { env::remove_var(name) }
        }

        restore_knob_env(prior);
    }

    /// The CONTROL, and the reason the two tests above are worth anything.
    ///
    /// A key that split on everything would satisfy them and be useless — it is
    /// what produces the 110 directories holding 18 identities that phase-353 W4
    /// exists to reduce. So: identical inputs must COLLIDE, and feature ORDER
    /// must not split.
    #[test]
    fn identical_inputs_share_a_probe_key() {
        let _g = env_lock();
        let prior = clear_knob_env();

        let a = probe_key(
            "x86_64-unknown-linux-gnu",
            &["rmw-zenoh".into(), "std".into()],
        );
        let b = probe_key(
            "x86_64-unknown-linux-gnu",
            &["rmw-zenoh".into(), "std".into()],
        );
        assert_eq!(a, b, "the same inputs produced two different probe keys");

        // Sorted internally, so order is not an input.
        let reordered = probe_key(
            "x86_64-unknown-linux-gnu",
            &["std".into(), "rmw-zenoh".into()],
        );
        assert_eq!(
            a, reordered,
            "feature ORDER split the probe key — that is a directory per spelling"
        );

        // A knob that is not set at all must not be conjured into the key.
        let c = probe_key(
            "x86_64-unknown-linux-gnu",
            &["rmw-zenoh".into(), "std".into()],
        );
        assert_eq!(
            a, c,
            "the key is not stable across calls with identical inputs"
        );

        restore_knob_env(prior);
    }

    /// Issue 1383 — the target dir is found by what the triple dir IS (named
    /// `$TARGET`), never by whether a name contains a hyphen.
    ///
    /// Case (c) is the one that was broken: `nros_scoped_target_dir` always
    /// yields a hyphenated dir, which the old heuristic read as a triple and
    /// answered with its parent (the repo root).
    #[test]
    fn target_dir_is_found_by_triple_identity_not_by_hyphen() {
        let host = "x86_64-unknown-linux-gnu";
        let cross = "thumbv7m-none-eabi";
        let cases: &[(&str, &str, &str)] = &[
            // (a) plain host build.
            // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
            ("/w/target/debug/build/x-0123/out", host, "/w/target"),
            // (b) --target build into a plain target dir.
            // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
            (
                "/w/target/thumbv7m-none-eabi/debug/build/x-0123/out",
                cross,
                "/w/target",
            ),
            // (c) host build into a HYPHENATED target dir — issue 1383.
            (
                // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
                "/w/target-param-services/debug/build/x-0123/out",
                host,
                "/w/target-param-services",
            ),
            // (d) --target build into a hyphenated target dir.
            (
                // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
                "/w/target-param-services/thumbv7m-none-eabi/debug/build/x-0123/out",
                cross,
                "/w/target-param-services",
            ),
            // (e) --target naming the HOST triple still has a triple level.
            (
                "/w/target-x/x86_64-unknown-linux-gnu/nros-fast-release/build/x-0123/out",
                host,
                "/w/target-x",
            ),
            // (f) a custom JSON target: dir and TARGET are the file stem.
            // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
            (
                "/w/target-y/my-custom/debug/build/x-0123/out",
                "my-custom",
                "/w/target-y",
            ),
        ];
        for (out, target, want) in cases {
            assert_eq!(
                target_dir_from_out_dir(Path::new(out), Some(target)).as_deref(),
                Some(Path::new(want)),
                "OUT_DIR={out} TARGET={target}"
            );
        }
        // A JSON spec passed as a PATH names its dir by stem.
        assert_eq!(
            target_dir_from_out_dir(
                // profile-literal-ok: dir vocabulary: test data for target_dir_from_out_dir()
                Path::new("/w/t/my-custom/debug/build/x-0123/out"),
                Some("/specs/my-custom.json"),
            )
            .as_deref(),
            Some(Path::new("/w/t"))
        );
        // No `build` ancestor: no answer, so the caller falls through to
        // `cargo metadata` rather than guessing.
        assert_eq!(
            target_dir_from_out_dir(Path::new("/nowhere/at/all"), Some(host)),
            None
        );
    }

    #[test]
    fn profile_dir_name_reads_custom_profile_from_out_dir() {
        let _g = env_lock();
        let prior = env::var_os("OUT_DIR");
        // Issue 0111: a custom-profile cross-compiled OUT_DIR. The profile dir
        // (`nros-fast-release`) must win over what `PROFILE` (`release`) reports.
        unsafe {
            env::set_var(
                "OUT_DIR",
                "/w/target/thumbv7m-none-eabi/nros-fast-release/build/nros-cpp-abc123/out",
            );
        }
        assert_eq!(profile_dir_name().as_deref(), Some("nros-fast-release"));
        // Host build (no triple component): still finds the profile dir.
        unsafe {
            // profile-literal-ok: dir vocabulary: test data for profile_dir_name()
            env::set_var("OUT_DIR", "/w/target/release/build/nros-deadbeef/out");
        }
        assert_eq!(profile_dir_name().as_deref(), Some("release"));
        // No `build` ancestor → None.
        unsafe {
            env::set_var("OUT_DIR", "/nowhere/at/all");
        }
        assert_eq!(profile_dir_name(), None);
        unsafe {
            match prior {
                Some(v) => env::set_var("OUT_DIR", v),
                None => env::remove_var("OUT_DIR"),
            }
        }
    }

    #[test]
    fn forwarded_features_reverses_cargo_feature_transform() {
        let _g = env_lock();
        // Clear any pre-existing CARGO_FEATURE_* the test runner may have set.
        let prior: Vec<String> = env::vars()
            .filter(|(k, _)| k.starts_with("CARGO_FEATURE_"))
            .map(|(k, _)| k)
            .collect();
        for k in &prior {
            unsafe {
                env::remove_var(k);
            }
        }
        unsafe {
            env::set_var("CARGO_FEATURE_RMW_ZENOH", "1");
            env::set_var("CARGO_FEATURE_PLATFORM_POSIX", "1");
            env::set_var("CARGO_FEATURE_SOMETHING_ELSE", "0"); // value != "1" → filtered
        }
        let mut got = forwarded_features();
        got.sort();
        assert_eq!(got, vec!["platform-posix", "rmw-zenoh"]);
        unsafe {
            env::remove_var("CARGO_FEATURE_RMW_ZENOH");
            env::remove_var("CARGO_FEATURE_PLATFORM_POSIX");
            env::remove_var("CARGO_FEATURE_SOMETHING_ELSE");
        }
    }
}
