//! Phase 172.E (driver) — metadata-mode build + run.
//!
//! Produces a component's `source-metadata.json` by compiling a tiny **host**
//! harness that links the component crate, runs its `Component::register`
//! against the in-memory `MetadataRecorder` (no transport, no RTOS task), and
//! serializes the recorder via `to_source_metadata_json`. This is the "compile
//! each component in a host-side metadata mode and invoke its entry path with a
//! fake context" step from the workflow design (the context was
//! ~~`ComponentContext`~~ then; phase-483 W3 hands `register` an `nros::Node`) — the input `nros
//! metadata` collects + the planner consumes.
//!
//! Scope (chosen 2026-05-28): the **driver** only. Hardening this execution
//! (resource limits, fs/network sandbox for untrusted component crates) is the
//! deferred 172.E sandbox; it wraps the `cargo` invocation here when it lands.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use eyre::{Result, WrapErr, bail, eyre};

#[derive(Debug, Clone)]
pub struct MetadataBuildOptions {
    /// Component id (e.g. `demo_pkg::talker`, or a bare `talker` for the
    /// Cargo `[package.metadata.nros.node]` shape). Diagnostics + probe dir
    /// naming; the Rust identity comes from `class` / `crate_name`.
    pub component_id: String,
    /// phase-307 W1 — the registered type's fully qualified path, verbatim
    /// from the manifest's `class`. `None` keeps the legacy
    /// `<crate>::<module>::Component` derivation from `component_id`.
    pub class: Option<String>,
    /// phase-307 W1 — rustc-visible crate name for the harness path dep.
    /// `None` falls back to `component_id`'s first `::` segment.
    pub crate_name: Option<String>,
    /// ROS package name (the `package` field of the emitted metadata).
    pub package: String,
    /// Component name (`Component::NAME`).
    pub component: String,
    pub executable: Option<String>,
    pub exported_symbol: Option<String>,
    /// The component crate directory (a Cargo path dependency of the harness).
    pub component_dir: PathBuf,
    /// nano-ros workspace root (for the `nros` path dependency).
    pub nano_ros_workspace: PathBuf,
    /// Where the harness writes the source-metadata JSON.
    pub output_path: PathBuf,
    /// Scratch directory for the generated harness crate.
    pub harness_dir: PathBuf,
    // phase-566 W4.
    /// The launch values the component is constructed with, `(name, baked
    /// text)` (`probe_seeds`, D1/D2): the same text a board's entry bakes.
    /// Empty for a component no launch names, which then runs on its
    /// declaration defaults as before.
    pub seeds: Vec<(String, String)>,
}

/// The registered type's path.
///
/// A declared `class` is authoritative: the shipping `nros::node!(Class)` shape
/// is `impl Component for Class` in the crate root, so the historical positional
/// guess below (`crate::module::Component`) names a type that does not exist
/// and the harness fails to compile. The guess survives only as the fallback
/// for legacy `crate::module` component manifests, where it IS the convention.
fn component_type_path(o: &MetadataBuildOptions) -> Option<String> {
    if let Some(class) = o.class.as_deref().filter(|c| !c.is_empty()) {
        return Some(class.to_string());
    }
    let mut parts = o.component_id.split("::").filter(|p| !p.is_empty());
    let krate = parts.next()?;
    let module = parts.next()?;
    Some(format!("{krate}::{module}::Component"))
}

fn crate_name(o: &MetadataBuildOptions) -> Option<&str> {
    if let Some(name) = o.crate_name.as_deref().filter(|n| !n.is_empty()) {
        return Some(name);
    }
    // A declared class is `<crate>::<Type>`; the legacy id is `<crate>::<module>`.
    // Either way the crate is the first segment.
    o.class
        .as_deref()
        .unwrap_or(&o.component_id)
        .split("::")
        .next()
        .filter(|s| !s.is_empty())
}

/// Why a component cannot be metadata-probed, when it cannot (issue 0286).
///
/// The probe is compiled AND RUN, so it is only meaningful where a runnable
/// binary can be produced. `--target <host>` (above) handles the common case
/// of a workspace whose `.cargo/config.toml` selects a board target: the
/// harness ignores that target and builds for the host. One case defeats it.
///
/// **`[unstable] build-std` is not target-scoped.** A config that sets
/// `build-std = ["std", "panic_abort"]` makes cargo rebuild `std` FROM SOURCE
/// for whatever it is building — including the harness under
/// `--target <host>`. NuttX's workspace did exactly this until phase-359 W7
/// took it off `std`, and also pointed `libc` at a NuttX-patched copy, which
/// phase-561 retired. The host `std` rebuild then failed on members that the
/// patched libc did not carry:
///
/// ```text
/// error[E0599]: no function or associated item named `default` found for
///               struct `timespec`
/// error: could not compile `std` (lib) due to 3 previous errors
/// Error: refresh source metadata for `nuttx_listener`
/// ```
///
/// There is no flag that turns `build-std` back off for one invocation, and
/// running outside the config walk-up is not an option — the `[patch]` entries
/// the harness needs live there. So such a component is simply un-probeable,
/// and the caller degrades to the sidecar-less path (the SystemModel bound)
/// rather than failing the build, exactly as it already does for a deploy-bound
/// crate or a non-Rust component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeBlocker {
    /// `[unstable] build-std` with a non-host `[build] target`: the host
    /// harness would rebuild `std` against that target's patched sysroot deps.
    BuildStdForForeignTarget { target: String },
}

impl core::fmt::Display for ProbeBlocker {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ProbeBlocker::BuildStdForForeignTarget { target } => write!(
                f,
                "cargo config sets `[unstable] build-std` for target `{target}`; \
                 build-std is not target-scoped, so the host probe would rebuild \
                 std against that target's patched sysroot deps and fail to compile"
            ),
        }
    }
}

/// Decide whether the component at `component_dir` can be probed, from the
/// cargo config governing it. `None` means "probe away".
///
/// `host` is the host triple. When it cannot be determined nothing is skipped
/// — the probe is attempted, keeping the pre-0286 behaviour rather than
/// silently dropping components.
pub fn probe_blocker(component_dir: &Path, host: Option<&str>) -> Option<ProbeBlocker> {
    let cfg = cargo_config_facts(component_dir)?;
    let target = cfg.build_target?;
    if !cfg.build_std {
        return None; // `--target <host>` already handles this case
    }
    if host.is_some_and(|h| h == target) {
        return None; // build-std, but FOR the host — nothing foreign about it
    }
    Some(ProbeBlocker::BuildStdForForeignTarget { target })
}

struct CargoConfigFacts {
    build_target: Option<String>,
    build_std: bool,
}

/// Read the nearest `.cargo/config.toml` walking up from `dir`.
///
/// Cargo merges configs closest-first; the first file that declares
/// `build.target` is the one that decides it, and `[unstable] build-std` is
/// read from that same file (the workspace/example root that sets a board
/// target is where build-std is configured in this repo).
fn cargo_config_facts(dir: &Path) -> Option<CargoConfigFacts> {
    for ancestor in dir.ancestors() {
        let Ok(raw) = std::fs::read_to_string(ancestor.join(".cargo").join("config.toml")) else {
            continue;
        };
        let Ok(parsed) = raw.parse::<toml::Value>() else {
            continue;
        };
        let build_target = parsed
            .get("build")
            .and_then(|b| b.get("target"))
            .and_then(|t| t.as_str())
            .map(str::to_string);
        if build_target.is_none() {
            continue;
        }
        let build_std = parsed
            .get("unstable")
            .and_then(|u| u.get("build-std"))
            .is_some();
        return Some(CargoConfigFacts {
            build_target,
            build_std,
        });
    }
    None
}

/// A component id as a cargo package-name segment.
///
/// issue 0522 — the harness package and its `[[bin]]` used to be named
/// `nros-metadata-probe` / `probe` for EVERY component. That is fine while each
/// probe owns a private target dir and fatal once they share one: cargo does not
/// hash the final artifact name, so two components would write the same
/// `<target>/<host>/<profile>/probe` and the second `cargo run` could execute
/// the first one's binary. Phase-340 W1 measured exactly that failure on the
/// fixture lane (four different talker binaries, one artifact path, silently
/// last-writer-wins).
fn probe_slug(component_id: &str) -> String {
    component_id
        .replace("::", "__")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The harness's `[[bin]]` name — issue 1904.
///
/// Issue 0522 made it `probe-<slug>` so two components in ONE workspace stop
/// writing the same uplifted `<target>/<host>/<profile>/probe`. But the target
/// dir is shared by EVERY harness that reaches [`probe_target_dir`]'s rung (2)
/// — every workspace in the checkout — and a component id is unique only
/// within a workspace. Measured: nine `probe_talker-<hash>` binaries in `deps/`
/// and one `debug/probe-talker`, holding whichever harness linked last. cargo
/// hashes the `deps/` name and NOT the uplifted one, and `cargo run` executes
/// the uplifted one, so two syncs naming the same component could run each
/// other's harness and write a sidecar describing the wrong component.
///
/// So the name carries the harness's own identity: the slug (to stay readable
/// in a `ls`) plus a hash of the harness DIRECTORY, which is one per
/// (checkout, workspace, component) by construction — two harnesses at one
/// directory are the same harness. Injective on that directory, so no two
/// harnesses sharing a target dir can share an uplift slot; the unit test
/// `probe_bin_name_is_unique_per_harness_not_per_component` holds it.
fn probe_bin_name(o: &MetadataBuildOptions) -> String {
    format!(
        "probe-{}-{}",
        probe_slug(&o.component_id),
        path_tag(&o.harness_dir)
    )
}

/// A short, stable hex tag for a path — its spelling, hashed. Used where a
/// directory's identity has to appear in a NAME (a `[[bin]]`, a path segment).
fn path_tag(p: &Path) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(p.as_os_str().as_encoded_bytes());
    format!("{digest:x}")[..12].to_string()
}

/// Where the probe harness compiles — issue 0522.
///
/// The harness SOURCE stays per component (it is generated, and each one deps a
/// different component crate). What moves is the cargo target dir, which used to
/// be `<harness>/target` — a private, full host build of the component and its
/// whole dependency graph, once per component. Measured 2026-08-12: **108 dirs,
/// 82.4 GiB**, and 162 of those trees held 312 libnros_core rlibs with only
/// **16 distinct `-C metadata` identities**, i.e. 296 literal repeats.
///
/// Resolution, widest sharing first:
///
/// 1. `<build root>/metadata-probe` — RFC-0070 R2's `<root>/<kind>` shape, the root
///    being `nros_build_paths::build_root` (`$NROS_BUILD_ROOT`, checkout-scoped).
/// 2. `<nano-ros checkout>/build/metadata-probe` — the same default the shell's
///    `nros_build_root` uses (`<repo>/build`), reached through the checkout the
///    harness ALREADY points its `nros` path dep at, so this needs no new input.
///    Every probe in a checkout shares one dir.
/// 3. `<probe-root>/metadata-probe/.shared-target` — when the nano-ros
///    workspace is an INSTALLED SDK (no `.git`) and `NROS_BUILD_ROOT` is unset,
///    or (2) cannot be created. An install is never written into, writable or
///    not (issue 2445: `nros_build_paths::shared_build_root`). Still shares
///    within a workspace, and is writable by construction because the
///    per-component harness dirs already live there.
///
/// (2) rather than "(1) or per-component" on purpose: `NROS_BUILD_ROOT` is a
/// function-local default in `build-root.sh`, not an exported variable, so a
/// plain `nros metadata --build` — and every cmake configure that shells the
/// CLI — sees it UNSET. A fix that only worked when it was set would have left
/// the measured 108 dirs exactly as they were.
///
/// Cargo already separates by triple below the root (`--target <host>` gives
/// `<dir>/<host>/<profile>/`), so the coordinate is not repeated here.
fn probe_target_dir(o: &MetadataBuildOptions) -> PathBuf {
    if let Some(shared) = shared_probe_dir(&o.nano_ros_workspace, "metadata-probe") {
        return shared;
    }
    match o.harness_dir.parent() {
        Some(parent) => parent.join(".shared-target"),
        None => o.harness_dir.join("target"),
    }
}

/// The checkout-wide directory `<kind>` for a probe build — rungs (1) and (2)
/// of [`probe_target_dir`]'s resolution, shared with the C/C++ probe's
/// Corrosion cargo root (`metadata_probe_cmake::configure_project`, phase-489
/// W4) so the two producers cannot disagree about where "this checkout's build
/// root" is. `None` when (2) cannot be created (a read-only installed SDK); each
/// caller then falls back to its own per-workspace directory.
///
/// Issue 1904 — rung (1) is CHECKOUT-scoped. `NROS_BUILD_ROOT` is an operator
/// path, and nothing stops two checkouts (a main checkout and its worktrees,
/// which inherit the shell) from naming the same one. A cargo target dir
/// serves exactly one workspace root (issue 0616): each checkout reaches
/// `nros` by its own absolute path, so sharing across checkouts buys no reuse
/// — only duplicate units, and a shared `probe-<component>` uplift slot. So a
/// root this checkout does not own gets this checkout's identity appended
/// (`nros_build_paths::checkout_scoped_root` — issue 1921 made that the ONE
/// rule for every build-cache kind, shell and Rust); a root inside this
/// checkout is unchanged, and
/// rung (2) is checkout-scoped by construction. Sharing ACROSS WORKSPACES
/// within one checkout stays — that is issue 0522's and phase-489 W4's reuse,
/// and it is correct once the uplift slot is per harness ([`probe_bin_name`]).
pub(crate) fn shared_probe_dir(nano_ros: &Path, kind: &str) -> Option<PathBuf> {
    // Issue 2445: never inside an installed SDK root, writable or not.
    shared_probe_dir_at(&nros_build_paths::shared_build_root(nano_ros)?, kind)
}

/// [`shared_probe_dir`] under an already-derived build root, so the rule is
/// testable without mutating the process environment. The root comes from
/// `nros_build_paths::build_root{,_in}` and from nowhere else: this used to
/// read `NROS_BUILD_ROOT` itself and scope it with a private copy of the rule
/// (issue 1904), which issue 1921 folded into the one derivation.
fn shared_probe_dir_at(root: &Path, kind: &str) -> Option<PathBuf> {
    let shared = root.join(kind);
    std::fs::create_dir_all(&shared).ok()?;
    Some(shared)
}

pub fn render_harness_cargo_toml(o: &MetadataBuildOptions) -> Result<String> {
    let krate = crate_name(o)
        .ok_or_else(|| eyre!("component id '{}' has no crate segment", o.component_id))?;
    // `[workspace]` — the harness is generated into an arbitrary scratch dir;
    // without its own (empty) workspace table cargo walks up and captures it
    // into whatever workspace encloses that dir ("current package believes
    // it's in a workspace when it's not") — e.g. a user running `nros
    // metadata --build` anywhere under a cargo workspace (issue 0202 triage).
    // History: `panic = "abort"` is issue 0288; the metadata executor is
    // phase-483 W3; the posix C port is issue 0288 layer 5.
    Ok(format!(
        // source-root: writes
        "[package]\n\
         name = \"nros-metadata-probe-{slug}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\n\
         [workspace]\n\n\
         # The component may be `#![no_std]`, and a host target\n\
         # defaults to `panic = \"unwind\"`, which needs std:\n\
         #   error: unwinding panics are not supported without std\n\
         # The probe only ever builds to RECORD what a component registers, so\n\
         # abort is the right strategy as well as the working one. Set here\n\
         # rather than asked of every example, because this is the probe\'s\n\
         # requirement, not theirs.\n\
         [profile.dev]\n\
         panic = \"abort\"\n\n\
         [profile.release]\n\
         panic = \"abort\"\n\n\
         [[bin]]\n\
         name = \"{bin}\"\n\
         path = \"src/main.rs\"\n\n\
         [dependencies]\n\
         nros = {{ path = {nros:?}, features = [\"alloc\", \"log\", \"rmw-cffi\", \"probe-descriptor-text\", \"probe-param-watch\"] }}\n\
         # A component registers into a REAL executor (its\n\
         # `register` gets the same `nros::Node` a program does), so the probe\n\
         # opens one on the `metadata` backend, which records and transmits\n\
         # nothing.\n\
         nros-rmw-metadata = {{ path = {rmw_metadata:?} }}\n\
         # A deploy-bound example deps its BOARD crate,\n\
         # whose C build provides the ~90 `nros_platform_*` extern-C ABI symbols\n\
         # that `nros-platform-cffi`'s `CffiPlatform` calls. On the host probe the\n\
         # board's cross-compiled C is skipped (`host_probe::skip_cross_build`), so\n\
         # those symbols go undefined and the probe fails at LINK. `posix-c-port`\n\
         # is the host-buildable C port that DEFINES them; depping it here makes\n\
         # the sole provider on the host (feature-unified onto the same\n\
         # `nros-platform-cffi` the component pulls) so the probe links and yields\n\
         # exact executor sizing instead of degrading to the timer-blind bound.\n\
         nros-platform-cffi = {{ path = {platform_cffi:?}, features = [\"posix-c-port\"] }}\n\
         {krate} = {{ path = {comp:?}, package = {pkg:?} }}\n",
        slug = probe_slug(&o.component_id),
        bin = probe_bin_name(o),
        nros = o
            .nano_ros_workspace
            .join("packages/api/nros")
            .display()
            .to_string(),
        platform_cffi = o
            .nano_ros_workspace
            .join("packages/platform/nros-platform-cffi")
            .display()
            .to_string(),
        comp = o.component_dir.display().to_string(),
        pkg = cargo_package_name(&o.component_dir).unwrap_or_else(|| krate.to_string()),
        rmw_metadata = o
            .nano_ros_workspace
            .join("packages/rmw/metadata")
            .display()
            .to_string(),
    ))
}

/// The component crate's REAL Cargo package name, read from its manifest.
///
/// The harness dep must be keyed by the rustc-visible crate name (so
/// `use <krate>::…` in `main.rs` resolves) but a path dependency is looked up
/// by PACKAGE name, and the two differ whenever an example is named with
/// hyphens (`qemu-rtic-action-client` → crate `qemu_rtic_action_client`). Cargo
/// resolves that with the `package = "…"` rename field; without it the build
/// fails "no matching package named `qemu_rtic_action_client` found".
///
/// Falls back to the crate name when the manifest can't be read — the
/// underscored-name case, which is the majority and was already working.
fn cargo_package_name(component_dir: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(component_dir.join("Cargo.toml")).ok()?;
    let parsed: toml::Value = manifest.parse().ok()?;
    parsed
        .get("package")?
        .get("name")?
        .as_str()
        .map(str::to_string)
}

pub fn render_harness_main(o: &MetadataBuildOptions) -> Result<String> {
    let type_path = component_type_path(o).ok_or_else(|| {
        eyre!(
            "component '{}' declares no `class` and its id is not `crate::module` \
             — cannot name the registered type",
            o.component_id
        )
    })?;
    let exe = o
        .executable
        .as_deref()
        .map(|e| format!("\n        .executable({e:?})"))
        .unwrap_or_default();
    let sym = o
        .exported_symbol
        .as_deref()
        .map(|s| format!("\n        .exported_symbol({s:?})"))
        .unwrap_or_default();
    // phase-566 W4 -- the launch values, as the literal slice a Rust entry
    // bakes (`{:?}` of a `str` is a valid Rust string literal).
    let seeds: String = o
        .seeds
        .iter()
        .map(|(k, v)| format!("\n    ({k:?}, {v:?}),"))
        .collect();
    // History: Phase 172.E (the harness), phase-483 W3 (the metadata
    // executor), issue 2166 (bare type), issue 0498 (temp + rename).
    Ok(format!(
        "// Generated metadata-mode harness. Records {type_path}'s\n\
         // declarations against an in-memory recorder, on an executor opened\n\
         // on the `metadata` backend; opens no transport.\n\
         // The posix C port DEFINES the `nros_platform_*` symbols the executor\n\
         // calls; naming the crate is what links it.\n\
         extern crate nros_platform_cffi as _;\n\
         // The launch values the node is constructed with (empty: none names it).\n\
         const SEEDS: &[(&str, &str)] = &[{seeds}\n];\n\
         fn main() {{\n\
         \x20   // Bare type: default const-params, which bound nothing under `alloc`.\n\
         \x20   let mut recorder: nros::MetadataRecorder = nros::MetadataRecorder::default();\n\
         \x20   let _ = nros_rmw_metadata::nros_rmw_metadata_register();\n\
         \x20   let config = nros::ExecutorConfig::new(\"\").rmw(\"metadata\");\n\
         \x20   let mut executor = nros::Executor::open(&config)\n\
         \x20       .expect(\"open the metadata backend\");\n\
         \x20   // And the parameter prose the code sets (description lengths).\n\
         \x20   nros::__macro::record_node_metadata_seeded_watching_prose::<{type_path}>(&mut recorder, &mut executor, SEEDS)\n\
         \x20       .expect(\"component register (metadata mode)\");\n\
         \x20   let export = nros::SourceMetadataExport::new({pkg:?}, {comp:?}){exe}{sym};\n\
         \x20   let json = recorder\n\
         \x20       .to_source_metadata_json(&export)\n\
         \x20       .expect(\"serialize source metadata\");\n\
         \x20   // Temp + rename, NOT `fs::write`, which truncates\n\
         \x20   // to zero and then fills. Concurrent fixture rows of one leaf\n\
         \x20   // read this path; an empty read surfaces as \"EOF at line 1\n\
         \x20   // column 0\" and reads like a bug in this harness. Inlined\n\
         \x20   // rather than calling `nros_cli_core::atomic_file` because this\n\
         \x20   // is a standalone generated crate that does not depend on the\n\
         \x20   // CLI. The temp is a sibling: rename(2) is atomic only within\n\
         \x20   // one filesystem.\n\
         \x20   // The CLI names a staging file of its own\n\
         \x20   // (`NROS_METADATA_OUT`) and stamps it into place; run by hand,\n\
         \x20   // the harness writes the sidecar itself.\n\
         \x20   let named = std::env::var_os(\"NROS_METADATA_OUT\");\n\
         \x20   let out = named\n\
         \x20       .as_deref()\n\
         \x20       .map(std::path::Path::new)\n\
         \x20       .unwrap_or(std::path::Path::new({out:?}));\n\
         \x20   let tmp = out.with_extension(format!(\"tmp.{{}}\", std::process::id()));\n\
         \x20   std::fs::write(&tmp, json).expect(\"write source metadata\");\n\
         \x20   std::fs::rename(&tmp, out).expect(\"rename source metadata\");\n\
         }}\n",
        pkg = o.package,
        comp = o.component,
        out = o.output_path.display().to_string(),
    ))
}

/// Issue 1603 — the ONLY cargo config the probe takes from the tree it sits in:
/// the `[patch]` rows.
///
/// The probe used to run with its cwd inside the leaf so cargo's config walk-up
/// would hand it the leaf's `[patch.crates-io]` rows (phase-307 W1). That walk
/// also handed it everything ELSE the leaf's sync-written `.cargo/config.toml`
/// carries — on NuttX the board's `include`d `[unstable] build-std = ["core",
/// "alloc", "panic_abort"]`, which no override subtracts (cargo MERGES config
/// arrays: neither `CARGO_UNSTABLE_BUILD_STD=""` nor `--config
/// 'unstable.build-std=[]'` removes an included list — both measured, `E0152
/// duplicate lang item in crate core`). The build road stopped reading the leaf
/// config for exactly this reason (RFC-0098 / phase-445: cargo runs from ABOVE
/// the leaf with `--config build/<image>/nros-cargo.toml`), so the probe takes
/// the same road: it runs from outside every config it is not meant to read,
/// and names the patch rows it IS meant to read with `--config`.
///
/// Collected from every `.cargo/config{,.toml}` cargo WOULD have read from
/// `harness_dir` upward, stopping at `cwd` (whose own chain cargo still reads):
/// each file's `include`s first, then the file itself, nearer directories
/// overriding farther ones — cargo's own precedence. A relative `path` is made
/// absolute against the directory that holds the `.cargo/` dir, which is how
/// cargo resolves a config path; the file written here lives elsewhere, so a
/// relative path would otherwise point at the wrong tree.
///
/// Issue 1829 — TWO chains, not one. The rows the leaf's own build reads sit
/// on the COMPONENT's chain: its patch authority is the nearest ancestor of
/// `component_dir` holding a `[workspace]` (`find_patch_authority`), and sync
/// writes the authority's `.cargo/config.toml` there. The harness sits under
/// `<ws>/build/nros-metadata/`, so in a colcon workspace whose Rust leaf is its
/// own cargo workspace (`examples/templates/local-msg-package`) the leaf's
/// config is a SIBLING of the harness's chain, never an ancestor: walking only
/// the harness chain found no row, the leaf's crates.io-named `nros` searched
/// crates.io, and #1817's resolution check then called the leaf unresolvable.
/// For a single-package leaf (harness under `<leaf>/build/`) the component
/// chain is a suffix of the harness chain, so nothing changes there. Component
/// chain first (farthest to nearest), then the harness-only directories, so a
/// row the harness's own tree states still wins.
///
/// `Ok(None)` when no file contributes a patch row: the probe then gets no
/// `--config` at all.
fn probe_patch_config(
    harness_dir: &Path,
    component_dir: &Path,
    cwd: &Path,
) -> Result<Option<PathBuf>> {
    let cwd_chain: Vec<PathBuf> = cwd.ancestors().map(Path::to_path_buf).collect();
    let below_cwd = |start: &Path| -> Vec<PathBuf> {
        start
            .ancestors()
            .take_while(|d| !cwd_chain.iter().any(|c| c == d))
            .map(Path::to_path_buf)
            .collect()
    };
    // Each chain nearest first, as `ancestors()` yields them.
    let component_chain = below_cwd(component_dir);
    let harness_only: Vec<PathBuf> = below_cwd(harness_dir)
        .into_iter()
        .filter(|d| !component_chain.contains(d))
        .collect();
    // Farthest first, so a nearer layer overrides a farther one.
    let mut merged = toml::Table::new();
    for dir in component_chain
        .iter()
        .rev()
        .chain(harness_only.iter().rev())
    {
        for name in ["config.toml", "config"] {
            let file = dir.join(".cargo").join(name);
            if file.is_file() {
                merge_patch(&mut merged, patch_rows_of(&file)?);
                break;
            }
        }
    }
    if merged.is_empty() {
        return Ok(None);
    }
    let mut doc = toml::Table::new();
    doc.insert("patch".to_string(), toml::Value::Table(merged));
    let out = harness_dir.join("nros-probe-patch.toml");
    write_if_changed(
        &out,
        // issue 1603
        &format!(
            "# Generated by the metadata probe: the [patch] rows of the\n\
             # cargo config the probe's directory sits under, and nothing else.\n{}",
            toml::to_string(&doc).wrap_err("serialize the probe's patch rows")?
        ),
    )?;
    Ok(Some(out))
}

/// The `[patch]` table of ONE config file, its `include`s merged under it, with
/// every relative `path` made absolute.
fn patch_rows_of(file: &Path) -> Result<toml::Table> {
    let raw = std::fs::read_to_string(file).wrap_err_with(|| format!("read {}", file.display()))?;
    let doc: toml::Table = raw
        .parse()
        .wrap_err_with(|| format!("parse {}", file.display()))?;
    let here = file.parent().unwrap_or(Path::new("."));
    let mut merged = toml::Table::new();
    // `include` — a string, or an array of strings / `{ path, optional }`
    // tables, each relative to the including file.
    let includes: Vec<(&str, bool)> = match doc.get("include") {
        Some(toml::Value::String(s)) => vec![(s.as_str(), false)],
        Some(toml::Value::Array(a)) => a
            .iter()
            .filter_map(|v| match v {
                toml::Value::String(s) => Some((s.as_str(), false)),
                toml::Value::Table(t) => t.get("path").and_then(|p| p.as_str()).map(|p| {
                    (
                        p,
                        t.get("optional").and_then(|o| o.as_bool()).unwrap_or(false),
                    )
                }),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for (entry, optional) in includes {
        // Issue 1920 — the leaf's generated settings file
        // (`build/<image>/nros-cargo.toml`) is written by the stage AFTER the
        // probe, from the probe's output, so the probe never reads it: present,
        // it is the previous sync's copy; absent (a removed `build/`), reading
        // it failed the probe, which failed sync before the stage that would
        // have recreated it — every later sync the same. Its `[patch]` rows are
        // not lost: sync writes the same rows into this config's own managed
        // block and the central patch include BEFORE the probe runs
        // (`write_patch_block`).
        if crate::cmd::leaf_settings::is_settings_include(entry) {
            continue;
        }
        let inc = here.join(entry);
        if !inc.is_file() {
            if optional {
                continue;
            }
            // Never "run `nros sync`": this runs INSIDE sync (issue 1920).
            bail!(
                // issue 0463.
                "{} includes {}, which does not exist. cargo refuses to read a config \
                 whose `include` target is missing, so nothing can resolve \
                 this package until that file is restored or the entry is removed from \
                 `include`.",
                file.display(),
                inc.display()
            );
        }
        merge_patch(&mut merged, patch_rows_of(&inc)?);
    }
    if let Some(toml::Value::Table(patch)) = doc.get("patch") {
        // A config's paths are relative to the directory holding its `.cargo/`.
        let base = here.parent().unwrap_or(here);
        let mut own = patch.clone();
        absolutize_patch_paths(&mut own, base);
        merge_patch(&mut merged, own);
    }
    Ok(merged)
}

/// `[patch.<registry>.<crate>]` — `over` wins per crate.
fn merge_patch(into: &mut toml::Table, over: toml::Table) {
    for (registry, crates) in over {
        match (into.get_mut(&registry), crates) {
            (Some(toml::Value::Table(dst)), toml::Value::Table(src)) => {
                for (k, v) in src {
                    dst.insert(k, v);
                }
            }
            (_, v) => {
                into.insert(registry, v);
            }
        }
    }
}

fn absolutize_patch_paths(patch: &mut toml::Table, base: &Path) {
    for (_, crates) in patch.iter_mut() {
        let toml::Value::Table(crates) = crates else {
            continue;
        };
        for (_, spec) in crates.iter_mut() {
            let toml::Value::Table(spec) = spec else {
                continue;
            };
            if let Some(toml::Value::String(p)) = spec.get_mut("path")
                && Path::new(p.as_str()).is_relative()
            {
                *p = base.join(p.as_str()).display().to_string();
            }
        }
    }
}

/// Generate the harness crate, then `cargo run` it so it writes the
/// source-metadata JSON to `output_path`.
///
/// The harness writes this process's staging file
/// ([`probe_staging_path`](crate::orchestration::metadata_refresh::probe_staging_path)),
/// and the result is renamed to `output_path` in one step, so a reader of the
/// sidecar never sees it half-written. It is unstamped; the refresh, which
/// stamps, calls [`build_metadata_staged`] instead.
pub fn build_metadata(o: &MetadataBuildOptions) -> Result<()> {
    let staged = build_metadata_staged(o)?;
    std::fs::rename(&staged, &o.output_path)
        .wrap_err_with(|| format!("move {} to {}", staged.display(), o.output_path.display()))
}

/// [`build_metadata`], leaving the result at the staging path it returns, for
/// a caller that stamps it into place (`metadata_refresh::stamp_probe`):
/// issue 2827, the sidecar's path only ever holds a stamped body there.
pub fn build_metadata_staged(o: &MetadataBuildOptions) -> Result<PathBuf> {
    let src = o.harness_dir.join("src"); // source-root: writes
    std::fs::create_dir_all(&src).wrap_err_with(|| format!("create {}", src.display()))?;
    write_if_changed(
        &o.harness_dir.join("Cargo.toml"),
        &render_harness_cargo_toml(o)?,
    )?;
    write_if_changed(&src.join("main.rs"), &render_harness_main(o)?)?;
    if let Some(parent) = o.output_path.parent() {
        std::fs::create_dir_all(parent).wrap_err_with(|| format!("create {}", parent.display()))?;
    }

    // The probe is a HOST binary — that is the whole reason one probe covers
    // every deploy target. But a standalone embedded example's
    // `.cargo/config.toml` sets `[build] target = "thumbv7m-none-eabi"`, and
    // the harness inherits it through cargo's config walk-up (which it must,
    // for the `[patch.crates-io]` entries). Without an explicit `--target` the
    // probe cross-compiles for the board and dies on `can't find crate for
    // std`. An explicit flag beats config, so name the host triple.
    let host = host_triple();
    let manifest = o.harness_dir.join("Cargo.toml");
    let target_dir = probe_target_dir(o);
    std::fs::create_dir_all(&target_dir)
        .wrap_err_with(|| format!("create probe target dir {}", target_dir.display()))?;
    // #0390 — capture stderr (still echoed live below) so a harness that dies
    // because a vendored `[source.*]` tree is absent can be translated from cargo's
    // raw four-`Caused by:` path error into `nros setup --source <name>`, the
    // vocabulary a CLI-provisioned user actually has. stdout is buffered too:
    // a failure whose cause reached stdout, or neither stream, used to be
    // reported as "no diagnostic captured", which names nothing a user can act
    // on. Both are echoed when the probe succeeds.
    // Issue 1603 — the probe takes the BUILD road's config convention: cargo
    // runs from outside the leaf (the nano-ros checkout it already points its
    // `nros` path dep at), and the leaf's `[patch]` rows -- the only part of
    // the leaf's config the probe needs -- are named with `--config`. See
    // `probe_patch_config`.
    let cwd = probe_cwd(o);
    let patch_config = probe_patch_config(&o.harness_dir, &o.component_dir, &cwd)?;
    let mut cmd = crate::builder::handoff::build_tool_command("cargo");
    cmd
        // phase-307 W1 — a Node pkg's generated interface deps
        // (`example_interfaces = { version = "*" }` and friends) exist ONLY as
        // `[patch.crates-io]` entries in the consuming workspace's config; the
        // probe used to run from inside that workspace so cargo's config
        // walk-up found them. Issue 1603: that walk-up also found the board's
        // `[unstable] build-std`, which no override subtracts, so the patch
        // rows now travel by `--config` and the cwd is outside the leaf.
        .current_dir(&cwd);
    if let Some(cfg) = &patch_config {
        cmd.arg("--config").arg(cfg);
    }
    let child = cmd
        .arg("run")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target")
        .arg(&host)
        .arg("--target-dir")
        .arg(&target_dir)
        // The harness inherits no pinned toolchain so a generated
        // `rust-toolchain.toml` elsewhere can't force a re-resolve.
        .env_remove("RUSTUP_TOOLCHAIN")
        // phase-359 W7 — `[unstable] build-std` is the SIBLING of the `--target`
        // override above, and it comes from the same place for the same reason:
        // the board's `cargo_config`, which a leaf inherits through cargo's
        // config walk-up. `--target` had to be overridden because the board's
        // is wrong for a HOST probe; `build-std` is wrong for exactly the same
        // reason, and an env var beats config the way an explicit flag does.
        //
        // phase-445 W6 note: the file that carried it into the walk-up used to
        // be the committed `<leaf>/.cargo/nros-board.toml` projection, which is
        // gone. The override is not: this probe may be invoked from a tree
        // where a parent config or a `--config` file still supplies one, and an
        // override that is now usually redundant costs nothing while removing
        // it would be a wrong-`core` link failure the day it is not.
        //
        // It stayed invisible while the NuttX boards said `build-std = ["std",
        // …]`: cargo then built `std` from source for the host too, which is
        // consistent, merely slow. Narrowing that to `["core", "alloc", …]`
        // made it build `core` from source and link it beside the PREBUILT host
        // `std` that depends on a different `core` — `duplicate lang item in
        // crate `core` (which `std` depends on): `sized``. The probe wants the
        // host's ordinary prebuilt libraries, which is what an empty value
        // selects.
        .env("CARGO_UNSTABLE_BUILD_STD", "")
        // A host probe logs in text whatever the image states (see
        // `PROBE_LOG_FORMAT`).
        .env(
            crate::orchestration::metadata_probe_cmake::PROBE_LOG_FORMAT.0,
            crate::orchestration::metadata_probe_cmake::PROBE_LOG_FORMAT.1,
        )
        // Issue 2827 -- the harness writes this process's staging file, never
        // the sidecar; the stamp moves it into place.
        .env(
            "NROS_METADATA_OUT",
            crate::orchestration::metadata_refresh::probe_staging_path(&o.output_path),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .wrap_err_with(|| format!("run metadata-mode harness for '{}'", o.component_id))?;
    let out = child
        .wait_with_output()
        .wrap_err_with(|| format!("run metadata-mode harness for '{}'", o.component_id))?;
    // Echo the captured stderr so the harness's own diagnostics are not lost —
    // but only when the probe SUCCEEDED.
    //
    // issue 0426: on failure this echo dumped the probe's full rustc output and
    // the caller then degraded QUIETLY (deploy-bound examples fall back to the
    // SystemModel bound). The operator saw a screenful of `error[E0432]` from a
    // build that exits 0, with nothing tying the two together — and a REAL
    // compile error in that package looked exactly the same. A failure's cause
    // belongs in the failure MESSAGE, which the caller prints on the same line
    // as the degradation; see the excerpt folded into `bail!` below.
    if out.status.success() {
        use std::io::Write;
        let _ = std::io::stdout().write_all(&out.stdout);
        let _ = std::io::stderr().write_all(&out.stderr);
    }
    if !out.status.success() {
        let code = out.status.code().unwrap_or(-1);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        // The first rustc diagnostic is what identifies the cause; the rest is
        // notes and a second copy under `--message-format`. Keep it short — this
        // rides inside a one-line "probe failed" report — but keep a cargo
        // error's root cause with it (issue 1898).
        let excerpt = harness_diagnostic(&stderr, &stdout, &rerun_line(&cmd));
        // The remedies below read both streams: a cause is a cause wherever
        // the harness printed it.
        let stderr = format!("{stderr}\n{stdout}");
        // #0390 — if the failure is a missing vendored `[source.*]` tree, name
        // the remedy in the user's vocabulary rather than leaving cargo's raw
        // path error. Index-driven (dest → package name), so it stays correct
        // as sources are added — never hand-written per build script.
        match load_source_index(&o.nano_ros_workspace)
            .as_ref()
            .and_then(|idx| missing_source_remedy(&stderr, idx))
        {
            Some(remedy) => bail!(
                "metadata-mode harness failed (exit {code}) for component '{}'\n  \
                 → a vendored source it resolves is not provisioned — {remedy}",
                o.component_id
            ),
            None => {
                // Issue 2324 — a host with no network gets the one variable
                // that builds from the carried stores.
                let hint = super::rust_toolchain::offline_hint(&stderr)
                    .map(|h| format!("\n  → {h}"))
                    .unwrap_or_default();
                bail!(
                    "metadata-mode harness failed (exit {code}) for component '{}': {excerpt}{hint}",
                    o.component_id
                )
            }
        }
    }
    // Issue 2827 -- the harness wrote the staging path, and the rewrite below
    // stays there.
    let staged = crate::orchestration::metadata_refresh::probe_staging_path(&o.output_path);
    if !staged.is_file() {
        bail!(
            "metadata-mode harness produced no source metadata at {}",
            staged.display()
        );
    }
    relativise_source_artifacts(&staged, &o.component_dir)?;
    Ok(staged)
}

/// Issue 1817 — why the COMPONENT's own manifest does not resolve, or `None`
/// when it does (or when cargo cannot say).
///
/// A deploy-bound probe failure degrades to the SystemModel bound (issue 0288),
/// because the probe compiles target code for the HOST and a board the host
/// cannot build is not the user's mistake. A manifest cargo cannot resolve is a
/// different failure: it is true of every target, so the image's own build
/// fails on it too, and degrading let `nros sync` print `sync: done.` and exit 0
/// over a leaf that names a feature its board crate does not have. This asks
/// the question in the probe's own resolution context (same cwd, same `[patch]`
/// rows), so a failure only the harness hits never reads as the leaf's.
///
/// `--locked`, so the check never writes a lockfile; a lock it would have had to
/// update is reported as `None` (undecided), never as the leaf's fault.
/// `Some` carries cargo's whole stderr.
pub fn component_resolution_error(o: &MetadataBuildOptions) -> Option<String> {
    let cwd = probe_cwd(o);
    let mut cmd = crate::builder::handoff::build_tool_command("cargo");
    cmd.current_dir(&cwd);
    // Issue 1829 — an unreadable patch config (a missing `include`) is a cargo
    // MANIFEST-PARSE error for the leaf's own build too, so it is the cause,
    // not something to drop and then report cargo's unpatched error instead.
    match probe_patch_config(&o.harness_dir, &o.component_dir, &cwd) {
        Ok(Some(cfg)) => {
            cmd.arg("--config").arg(cfg);
        }
        Ok(None) => {}
        Err(e) => return Some(format!("{e:#}")),
    }
    let out = cmd
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
        ])
        .arg(o.component_dir.join("Cargo.toml"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if out.status.success() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("--locked") {
        return None;
    }
    // All of it, not `first_diagnostic`: a resolver error's first line is
    // `failed to select a version for `x``, and the CAUSE (`… does not have
    // that feature`) comes several lines later. This becomes a hard error of
    // its own, not a one-line degrade report.
    // Cargo's progress lines (`Updating crates.io index`) are not the cause.
    let progress = ["Updating ", "Downloading ", "Downloaded ", "Locking "];
    let cause: Vec<&str> = stderr
        .lines()
        .filter(|l| !progress.iter().any(|p| l.trim_start().starts_with(p)))
        .collect();
    Some(cause.join("\n").trim().to_string())
}

/// Issue 1603 — where the probe's cargo runs: the nano-ros checkout the
/// harness already points its `nros` path dep at, which is outside every leaf
/// and workspace config (so cargo reads only that checkout's own config chain,
/// as any build of an in-tree crate does). Falls back to the harness dir's
/// filesystem root when that checkout cannot be named.
pub(crate) fn probe_cwd(o: &MetadataBuildOptions) -> PathBuf {
    if o.nano_ros_workspace.is_dir() {
        return o.nano_ros_workspace.clone();
    }
    o.harness_dir
        .ancestors()
        .last()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The first rustc diagnostic line from a captured stderr, for folding a probe
/// failure's CAUSE into its one-line report (issue 0426).
///
/// Deliberately the first `error…` line and nothing else: the caller renders
/// this inside `"<pkg>::<component> (deploy-bound probe failed: …)"`, and a
/// multi-line rustc dump there is what this issue exists to stop. Falls back to
/// the last non-empty line when nothing matches, so a non-rustc failure (a
/// linker, a missing binary) still says something.
///
/// Issue 1898 — a cargo error carries the root cause of its `Caused by:` chain
/// on the same line: `failed to get <dep>` alone cannot tell a network flake
/// from a resolution defect, and nothing else keeps the harness stderr.
fn first_diagnostic(stderr: &str) -> Option<String> {
    nros_cargo_profile::diagnostic::first_error_with_cause(stderr, |l| l.starts_with("error"))
        .or_else(|| panic_message(stderr))
        .or_else(|| {
            stderr
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .map(str::to_string)
        })
}

/// The cause of a failed harness run, from whichever stream carried it.
///
/// stderr first, as cargo and a panic print there; then stdout, for a harness
/// that reported its failure there. When neither stream holds a line, say so
/// and give the command that reproduces the run, rather than a placeholder that
/// names nothing to do: an offline host reached that placeholder with no word
/// about the network or the crate it needed.
fn harness_diagnostic(stderr: &str, stdout: &str, rerun: &str) -> String {
    first_diagnostic(stderr)
        .or_else(|| first_diagnostic(stdout).map(|d| format!("{d} (on stdout)")))
        .unwrap_or_else(|| {
            format!(
                "the harness printed nothing on stderr or stdout; run it by hand to \
                 see why: {rerun}"
            )
        })
}

/// The probe's cargo command as a line a user can paste: the directory it ran
/// in, then the program and its arguments.
fn rerun_line(cmd: &std::process::Command) -> String {
    let args = std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    match cmd.get_current_dir() {
        Some(dir) => format!("cd {} && {args}", dir.display()),
        None => args,
    }
}

/// The message of a Rust panic in the harness — the line AFTER `panicked at …`.
///
/// issue 0699: the harness can fail at RUN time rather than build time, and then
/// there is no line starting with `error`. `first_diagnostic` fell through to
/// "last non-empty line", which is `note: run with RUST_BACKTRACE=1 …` — so a
/// `Metadata(NameTooLong)` panic reached the operator as four frames naming a
/// component and an exit code and nothing about the cause. Re-running the staged
/// harness by hand was the only way to see it, and nothing tells the user that
/// directory exists.
///
/// Same shape as `nros_tests::skip_marker` one lane over, and it is keyed the
/// same way for the same reason: the informative text is defined by its position
/// (immediately after the panic header), not by a substring search over the whole
/// stream — a build that merely PRINTS the word would otherwise be misreported.
fn panic_message(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr.lines().map(str::trim).collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("thread '") && l.contains("panicked at"))?;
    let msg = lines
        .get(at + 1)
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .unwrap_or(lines[at]);
    Some(format!("{} ({})", msg, lines[at]))
}

/// Rewrite absolute source paths in the harness output to be relative to the
/// component package.
///
/// `SourceLocation::caller()` records `core::panic::Location::caller().file()`,
/// and rustc emits that ABSOLUTE whenever the recording crate is compiled as a
/// path dependency from a different working directory — which is exactly how
/// the harness builds it. So the JSON lands with the recording user's HOME
/// directory baked into `source.artifact` — in a TRACKED file, so anyone who
/// syncs the workspace dirties the tree with their own paths.
/// `check-absolute-paths` catches it, but only after the fact.
///
/// This is the issue-0320 class one layer over: models were taught to record
/// relative paths by passing `--bringup-root` to the resolver, and the metadata
/// writer never got the same treatment.
///
/// Done as a textual prefix strip rather than a parse/reserialise so the
/// harness keeps sole ownership of the file's formatting — reserialising would
/// silently reformat every generated metadata file the first time this ran.
/// `--remap-path-prefix` via `RUSTFLAGS` would fix it at the source, but the
/// env var REPLACES any `[build] rustflags` from the workspace's
/// `.cargo/config.toml`, which the embedded packages here rely on.
fn relativise_source_artifacts(output_path: &Path, component_dir: &Path) -> Result<()> {
    let text = std::fs::read_to_string(output_path)
        .wrap_err_with(|| format!("read source metadata {}", output_path.display()))?;
    // Both spellings: the recorded path may or may not be canonicalised.
    let mut prefixes: Vec<String> = Vec::new();
    if let Ok(canon) = component_dir.canonicalize() {
        prefixes.push(format!("{}/", canon.display()));
    }
    let plain = format!("{}/", component_dir.display());
    if !prefixes.contains(&plain) {
        prefixes.push(plain);
    }
    let mut out = text.clone();
    for prefix in &prefixes {
        // Only inside JSON string values, so a prefix appearing bare in some
        // other context is left alone.
        out = out.replace(&format!("\"{prefix}"), "\"");
    }
    if out != text {
        // Issue 0498 — atomic, like every other writer of this path.
        crate::atomic_file::atomic_write(output_path, &out)
            .wrap_err_with(|| format!("write source metadata {}", output_path.display()))?;
    }
    Ok(())
}

/// The host target triple, from `rustc -vV`.
///
/// Falls back to no explicit target when rustc cannot be read; a workspace
/// whose config sets no `[build] target` then behaves exactly as before.
pub fn host_triple() -> String {
    let out = Command::new("rustc").arg("-vV").output();
    if let Ok(out) = out
        && let Ok(text) = String::from_utf8(out.stdout)
        && let Some(line) = text.lines().find(|l| l.starts_with("host: "))
    {
        return line["host: ".len()..].trim().to_string();
    }
    // Best-effort default; the common host in this repo's CI + dev images.
    "x86_64-unknown-linux-gnu".to_string()
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    // issue 0562 — delegates; this copy also lacked the ATOMICITY half.
    crate::atomic_file::atomic_write(path, contents)
}

#[cfg(test)]
mod probe_blocker_tests {
    use super::*;

    fn write_cfg(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".cargo")).unwrap();
        std::fs::write(dir.join(".cargo").join("config.toml"), body).unwrap();
    }

    /// Issue 0286 — the nuttx shape: a foreign `[build] target` PLUS
    /// `[unstable] build-std`. build-std is not target-scoped, so even the
    /// `--target <host>` harness would rebuild std against that target's
    /// patched sysroot deps. Must be reported un-probeable, not attempted.
    #[test]
    fn build_std_with_a_foreign_target_is_unprobeable() {
        let dir = tempfile::tempdir().unwrap();
        write_cfg(
            dir.path(),
            "[build]\ntarget = \"armv7a-nuttx-eabihf\"\n\
             [unstable]\nbuild-std = [\"std\", \"panic_abort\"]\n",
        );
        assert_eq!(
            probe_blocker(dir.path(), Some("x86_64-unknown-linux-gnu")),
            Some(ProbeBlocker::BuildStdForForeignTarget {
                target: "armv7a-nuttx-eabihf".to_string()
            })
        );
    }

    /// The mps2-an385-baremetal shape: a foreign target but NO build-std. The
    /// `--target <host>` flag already covers it, so it stays probeable —
    /// skipping it would silently cost that lane its exact executor sizing.
    #[test]
    fn a_foreign_target_without_build_std_stays_probeable() {
        let dir = tempfile::tempdir().unwrap();
        write_cfg(
            dir.path(),
            "[build]\ntarget = \"thumbv7m-none-eabi\"\n\
             [target.thumbv7m-none-eabi]\nrunner = \"qemu-system-arm -kernel\"\n",
        );
        assert_eq!(
            probe_blocker(dir.path(), Some("x86_64-unknown-linux-gnu")),
            None
        );
    }

    /// build-std FOR the host is not foreign — nothing to skip.
    #[test]
    fn build_std_for_the_host_target_is_probeable() {
        let dir = tempfile::tempdir().unwrap();
        write_cfg(
            dir.path(),
            "[build]\ntarget = \"x86_64-unknown-linux-gnu\"\n\
             [unstable]\nbuild-std = [\"std\"]\n",
        );
        assert_eq!(
            probe_blocker(dir.path(), Some("x86_64-unknown-linux-gnu")),
            None
        );
    }

    /// No config, or a config selecting no target: plain host build.
    #[test]
    fn no_build_target_is_probeable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            probe_blocker(dir.path(), Some("x86_64-unknown-linux-gnu")),
            None
        );
        write_cfg(dir.path(), "[net]\nretry = 3\n");
        assert_eq!(
            probe_blocker(dir.path(), Some("x86_64-unknown-linux-gnu")),
            None
        );
    }

    /// An unknown host must not cause wholesale skipping — attempting the
    /// probe and failing loudly beats silently under-counting every executor.
    #[test]
    fn an_unknown_host_never_skips() {
        let dir = tempfile::tempdir().unwrap();
        write_cfg(
            dir.path(),
            "[build]\ntarget = \"armv7a-nuttx-eabihf\"\n\
             [unstable]\nbuild-std = [\"std\"]\n",
        );
        // Host unknown -> the foreign-target comparison can't be made, but the
        // blocker is still reported: build-std + a target we cannot prove is
        // the host is exactly the failing shape.
        assert!(probe_blocker(dir.path(), None).is_some());
    }

    /// The config nearest the component wins, matching cargo's own merge.
    #[test]
    fn the_nearest_config_decides() {
        let root = tempfile::tempdir().unwrap();
        write_cfg(
            root.path(),
            "[build]\ntarget = \"armv7a-nuttx-eabihf\"\n\
             [unstable]\nbuild-std = [\"std\"]\n",
        );
        let inner = root.path().join("pkg");
        write_cfg(&inner, "[build]\ntarget = \"x86_64-unknown-linux-gnu\"\n");
        assert_eq!(
            probe_blocker(&inner, Some("x86_64-unknown-linux-gnu")),
            None,
            "the closer config selects the host, so the outer nuttx one must not apply"
        );
    }
}

/// Load the SDK index from the nano-ros workspace root, or `None` if it is
/// absent / unparseable — a missing index must never turn a build failure into
/// a panic; the #0390 remedy hint is best-effort.
fn load_source_index(
    nano_ros_workspace: &Path,
) -> Option<crate::orchestration::sdk_index::SdkIndex> {
    crate::orchestration::sdk_index::SdkIndex::load(&nano_ros_workspace.join("nros-sdk-index.toml"))
        .ok()
}

/// #0390 — scan a metadata-harness stderr for the first `[source.*]` `dest` path
/// that appears and return `run: nros setup --source <name>`. cargo names the
/// ABSOLUTE path; `dest` is its workspace-relative suffix, so `contains`
/// matches. `None` when no known source path is implicated. Index-driven, so it
/// stays correct as sources are added — never hand-written per build script.
fn missing_source_remedy(
    stderr: &str,
    index: &crate::orchestration::sdk_index::SdkIndex,
) -> Option<String> {
    index.source.iter().find_map(|(name, src)| {
        let dest = src.dest.as_deref()?;
        (!dest.is_empty() && stderr.contains(dest))
            .then(|| format!("run: nros setup --source {name}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 1603 — the probe reads the leaf's PATCH rows and nothing else.
    ///
    /// The NuttX shape: the leaf's sync-written config `include`s the board's
    /// `[unstable] build-std` and a generated-rows sidecar, and carries an
    /// in-repo patch inline. The extracted file must hold both patch sources,
    /// with the inline one's relative path made absolute against the leaf (the
    /// file lives elsewhere), and NO `unstable` table -- that table is the
    /// `E0152 duplicate lang item` no override could subtract.
    #[test]
    fn the_probe_takes_only_the_leafs_patch_rows() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("checkout");
        let leaf = root.path().join("leaf");
        let harness = leaf.join("build/metadata-probe/c");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(leaf.join(".cargo")).unwrap();
        std::fs::create_dir_all(&harness).unwrap();
        std::fs::write(
            leaf.join(".cargo/board.toml"),
            "[unstable]\nbuild-std = [\"core\", \"alloc\", \"panic_abort\"]\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join(".cargo/nros-managed-patch.toml"),
            "[patch.crates-io]\nstd_msgs = { path = \"generated/std_msgs\" }\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join(".cargo/config.toml"),
            "include = [\"board.toml\", \"nros-managed-patch.toml\"]\n\
             [build]\ntarget = \"armv7a-nuttx-eabihf\"\n\
             [patch.crates-io]\nnros-log = { path = \"../nros-log\" }\n",
        )
        .unwrap();

        let out = probe_patch_config(&harness, &leaf, &cwd)
            .unwrap()
            .expect("the leaf has patch rows");
        let text = std::fs::read_to_string(&out).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        assert!(doc.get("unstable").is_none(), "no build-std: {text}");
        assert!(doc.get("build").is_none(), "no target: {text}");
        let crates = doc["patch"]["crates-io"].as_table().unwrap();
        assert_eq!(
            crates["std_msgs"]["path"].as_str().unwrap(),
            leaf.join("generated/std_msgs").display().to_string(),
            "{text}"
        );
        assert_eq!(
            crates["nros-log"]["path"].as_str().unwrap(),
            leaf.join("../nros-log").display().to_string(),
            "{text}"
        );

        // A config ABOVE the cwd is cargo's own chain and is not re-read.
        let none = probe_patch_config(&cwd.join("sub"), &cwd.join("sub"), &cwd).unwrap();
        assert!(none.is_none());
    }

    /// Issue 1829 — a colcon workspace whose Rust leaf is its own cargo
    /// workspace keeps its patch rows in `<ws>/src/<leaf>/.cargo/`, a SIBLING
    /// of the harness's `<ws>/build/nros-metadata/…` chain. The probe must take
    /// them from the component's chain, or the leaf's crates.io-named `nros`
    /// searches crates.io and #1817 calls the leaf unresolvable.
    #[test]
    fn the_probe_takes_a_sibling_leafs_patch_rows() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("checkout");
        let ws = root.path().join("ws");
        let leaf = ws.join("src/rust_consumer");
        let harness = ws.join("build/nros-metadata/metadata-probe/rust_consumer");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(leaf.join(".cargo")).unwrap();
        std::fs::create_dir_all(ws.join(".cargo")).unwrap();
        std::fs::create_dir_all(&harness).unwrap();
        std::fs::write(
            root.path().join("nros-patch.toml"),
            "[patch.crates-io]\nnros = { path = \"/checkout/packages/api/nros\" }\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join(".cargo/config.toml"),
            "include = [\"../../../../nros-patch.toml\"]\n\
             [patch.crates-io]\nnros-platform = { path = \"../../plat\" }\n",
        )
        .unwrap();
        // A farther layer the leaf's nearer one overrides.
        std::fs::write(
            ws.join(".cargo/config.toml"),
            "[patch.crates-io]\nnros-platform = { path = \"wrong\" }\n",
        )
        .unwrap();

        let out = probe_patch_config(&harness, &leaf, &cwd)
            .unwrap()
            .expect("the sibling leaf's rows must be found");
        let text = std::fs::read_to_string(&out).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        let crates = doc["patch"]["crates-io"].as_table().unwrap();
        assert_eq!(
            crates["nros"]["path"].as_str().unwrap(),
            "/checkout/packages/api/nros",
            "{text}"
        );
        assert_eq!(
            crates["nros-platform"]["path"].as_str().unwrap(),
            leaf.join("../../plat").display().to_string(),
            "{text}"
        );

        // The pre-1829 walk (harness chain only) found nothing of the leaf's.
        let only_ws = probe_patch_config(&harness, &harness, &cwd)
            .unwrap()
            .unwrap();
        let text = std::fs::read_to_string(&only_ws).unwrap();
        assert!(!text.contains("packages/api/nros"), "{text}");
    }

    /// Issue 1920 — the leaf's generated settings include is the output of the
    /// stage AFTER the probe, so the probe never reads it. Absent (a removed
    /// `build/`), reading it failed the probe, which failed `nros sync` before
    /// the stage that would have written it: every later sync the same.
    /// Present, its rows are the previous sync's copy of rows the leaf's own
    /// managed block already carries.
    #[test]
    fn the_probe_never_reads_the_generated_settings_include() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("checkout");
        let leaf = root.path().join("leaf");
        let harness = leaf.join("build/nros-metadata/metadata-probe/c");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(leaf.join(".cargo")).unwrap();
        std::fs::create_dir_all(&harness).unwrap();
        std::fs::write(
            root.path().join("nros-patch.toml"),
            "[patch.crates-io]\nnros = { path = \"/checkout/packages/api/nros\" }\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join(".cargo/config.toml"),
            "include = [\"../../nros-patch.toml\", \"../build/linux/nros-cargo.toml\"]\n\
             [patch.crates-io]\nnros-rmw-zenoh = { path = \"../rmw\" }\n",
        )
        .unwrap();

        // The absorbing state: the include names a settings file nothing wrote.
        let out = probe_patch_config(&harness, &leaf, &cwd)
            .expect("a missing generated settings include must not fail the probe")
            .expect("the leaf's own rows remain");
        let text = std::fs::read_to_string(&out).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        let crates = doc["patch"]["crates-io"].as_table().unwrap();
        assert!(crates.contains_key("nros"), "{text}");
        assert!(crates.contains_key("nros-rmw-zenoh"), "{text}");

        // Present: still not read, so the probe's rows do not depend on
        // whether a later stage has run.
        std::fs::create_dir_all(leaf.join("build/linux")).unwrap();
        std::fs::write(
            leaf.join("build/linux/nros-cargo.toml"),
            "[patch.crates-io]\nfrom-a-later-stage = { path = \"x\" }\n",
        )
        .unwrap();
        let out = probe_patch_config(&harness, &leaf, &cwd).unwrap().unwrap();
        let again = std::fs::read_to_string(&out).unwrap();
        assert!(!again.contains("from-a-later-stage"), "{again}");
        assert_eq!(
            text, again,
            "the probe's rows changed with a later stage's file"
        );
    }

    /// Issue 1920 — a missing `include` that is NOT the generated settings file
    /// is still the leaf's error, and its text names what to do about it. It is
    /// raised inside `nros sync`, so naming `nros sync` as the remedy would send
    /// the operator round the same loop.
    #[test]
    fn a_missing_include_names_a_remedy_other_than_the_failing_command() {
        let root = tempfile::tempdir().unwrap();
        let leaf = root.path().join("leaf");
        std::fs::create_dir_all(leaf.join(".cargo")).unwrap();
        std::fs::write(
            leaf.join(".cargo/config.toml"),
            "include = [\"gone.toml\"]\n",
        )
        .unwrap();
        let err = patch_rows_of(&leaf.join(".cargo/config.toml"))
            .expect_err("a missing hand-written include is an error");
        let msg = format!("{err:#}");
        assert!(msg.contains("gone.toml"), "{msg}");
        assert!(msg.contains("restored") && msg.contains("removed"), "{msg}");
        assert!(
            !msg.contains("nros sync") && !msg.contains("nros configure"),
            "names the failing command: {msg}"
        );
    }

    /// issue 0699 — a RUNTIME failure in the harness must reach the operator.
    ///
    /// There is no `error`-prefixed line in this stream, so the old fallback
    /// ("last non-empty line") reported the backtrace note and the real cause —
    /// `Metadata(NameTooLong)`, which only happens at some workspace depths —
    /// never appeared in `nros sync`'s output at all.
    #[test]
    fn a_harness_panic_is_the_diagnostic_not_the_backtrace_note() {
        let stderr = "\
   Compiling listener_pkg v0.0.0
    Finished `dev` profile [unoptimized] target(s) in 1.2s
     Running `target/debug/metadata-probe`
thread 'main' panicked at src/main.rs:7:10:
component register (metadata mode): Metadata(NameTooLong)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
";
        let got = first_diagnostic(stderr).unwrap();
        assert!(
            got.contains("Metadata(NameTooLong)"),
            "the panic message must survive, got {got:?}"
        );
        assert!(
            got.contains("src/main.rs:7:10"),
            "and so must where it happened, got {got:?}"
        );
        assert!(
            !got.starts_with("note:"),
            "the backtrace note is what this replaces, got {got:?}"
        );
    }

    /// Issue 1898 — the tier-2 nightly's red said `failed to get
    /// ros-launch-manifest-model` and nothing about why. The reason is the last
    /// block of cargo's `Caused by:` chain, and it must ride on the same line.
    #[test]
    fn a_cargo_dependency_failure_reports_its_root_cause() {
        let stderr = "\
    Updating git repository `https://github.com/nano-ros-project/ros-launch-manifest.git`
error: failed to get `ros-launch-manifest-model` as a dependency of package `nros-macros v0.6.0 (/w/packages/core/nros-macros)`

Caused by:
  failed to load source for dependency `ros-launch-manifest-model`

Caused by:
  Unable to update https://github.com/nano-ros-project/ros-launch-manifest.git?tag=v0.1.57

Caused by:
  failed to resolve address for github.com: Temporary failure in name resolution; class=Net (12)
";
        let got = first_diagnostic(stderr).unwrap();
        assert!(
            got.starts_with("error: failed to get `ros-launch-manifest-model`"),
            "{got}"
        );
        assert!(
            got.ends_with("Temporary failure in name resolution; class=Net (12))"),
            "the cause must survive: {got}"
        );
        assert!(!got.contains('\n'), "still one line: {got}");
    }

    /// A failed harness run always says why or how to find out: stderr's cause
    /// first, then stdout's, and with neither the command that reproduces the
    /// run. "no diagnostic captured" told an offline host nothing.
    #[test]
    fn a_harness_failure_names_its_cause_or_the_rerun_command() {
        let rerun = "cd /w && cargo run --quiet --manifest-path /h/Cargo.toml";
        let both = harness_diagnostic(
            "error: failed to get `log`\n",
            "error: from stdout\n",
            rerun,
        );
        assert_eq!(both, "error: failed to get `log`");
        let out = harness_diagnostic("", "error: metadata write failed\n", rerun);
        assert_eq!(out, "error: metadata write failed (on stdout)");
        let none = harness_diagnostic("", "  \n", rerun);
        assert!(none.contains("printed nothing"), "{none}");
        assert!(none.ends_with(rerun), "{none}");
        assert!(!none.contains("no diagnostic captured"), "{none}");
    }

    /// The rerun line is the directory and the full command, pasteable.
    #[test]
    fn the_rerun_line_is_the_directory_and_the_command() {
        let mut cmd = crate::builder::handoff::build_tool_command("cargo");
        cmd.current_dir("/w").arg("run").arg("--quiet");
        assert_eq!(rerun_line(&cmd), "cd /w && cargo run --quiet");
    }

    /// A build failure still wins: a rustc diagnostic is the more specific
    /// answer, and it is the common case (#0426).
    #[test]
    fn a_rustc_error_still_outranks_a_panic() {
        let stderr = "\
error[E0432]: unresolved import `std_msgs`
thread 'main' panicked at src/main.rs:7:10:
some later noise
";
        assert!(
            first_diagnostic(stderr)
                .unwrap()
                .starts_with("error[E0432]")
        );
    }

    #[test]
    fn missing_source_remedy_names_the_setup_command() {
        // Loads the REAL shipped index, so this also asserts the dest→package
        // mapping matches the sources #0390 hit (px4-rs, xrce).
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|p| p.join("nros-sdk-index.toml").is_file())
            .expect("nros-sdk-index.toml above the crate");
        let idx = load_source_index(root).expect("index loads");

        // Synthetic cargo output. The prefix is deliberately not a home-directory
        // path:
        // `check-absolute-paths` scans tracked sources textually and cannot tell
        // a fixture string from a real baked-in build-host path.
        let px4 = "error: failed to load source for dependency `px4`\n  \
                   Caused by: unable to update \
                   /wsroot/third-party/px4/px4-rs";
        assert_eq!(
            missing_source_remedy(px4, &idx).as_deref(),
            Some("run: nros setup --source px4-rs")
        );

        let xrce = "nros-rmw-xrce-cffi: vendored `micro-xrce-dds-client` source root \
                    /wsroot/packages/rmw/xrce/xrce-sys/micro-xrce-dds-client/src/c \
                    is missing";
        assert_eq!(
            missing_source_remedy(xrce, &idx).as_deref(),
            Some("run: nros setup --source micro-xrce-dds-client")
        );

        assert!(missing_source_remedy("error: some unrelated failure", &idx).is_none());
    }

    fn opts() -> MetadataBuildOptions {
        MetadataBuildOptions {
            component_id: "demo_pkg::talker".into(),
            class: None,
            crate_name: None,
            package: "demo_pkg".into(),
            component: "talker".into(),
            executable: Some("talker".into()),
            exported_symbol: Some("nros_component_talker".into()),
            component_dir: PathBuf::from("/ws/src/demo_pkg"),
            nano_ros_workspace: PathBuf::from("/nano-ros"),
            output_path: PathBuf::from("/out/talker.metadata.json"),
            harness_dir: PathBuf::from("/scratch/probe"),
            seeds: Vec::new(),
        }
    }

    /// Issue 1817 — a manifest cargo cannot resolve is named, with cargo's own
    /// error; one that resolves (here stopped only by `--locked`, since it has
    /// no lockfile) is not the component's fault. Path deps only, so cargo
    /// never reaches a registry, and `cargo metadata` compiles nothing.
    #[test]
    fn component_resolution_error_names_an_unresolvable_manifest_only() {
        let root = tempfile::tempdir().unwrap();
        let write = |rel: &str, body: &str| {
            let p = root.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        write(
            "board/Cargo.toml",
            "[package]\nname = \"board\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[features]\nrmw-zenoh = []\n",
        );
        write("board/src/lib.rs", "");
        let leaf = |feature: &str| {
            format!(
                "[package]\nname = \"leaf\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
                 [dependencies]\nboard = {{ path = \"../board\", features = [\"{feature}\"] }}\n"
            )
        };
        write("leaf/src/lib.rs", "");
        let o = MetadataBuildOptions {
            component_dir: root.path().join("leaf"),
            nano_ros_workspace: root.path().to_path_buf(),
            harness_dir: root.path().join("leaf/build/probe"),
            ..opts()
        };

        write("leaf/Cargo.toml", &leaf("board-entry"));
        let why = component_resolution_error(&o).expect("an unknown feature must not resolve");
        assert!(why.contains("board-entry"), "{why}");

        write("leaf/Cargo.toml", &leaf("rmw-zenoh"));
        assert_eq!(component_resolution_error(&o), None);
        assert!(!root.path().join("leaf/Cargo.lock").exists());
    }

    #[test]
    fn type_path_and_crate_name_legacy_positional_guess() {
        let o = opts();
        assert_eq!(
            component_type_path(&o).as_deref(),
            Some("demo_pkg::talker::Component")
        );
        assert_eq!(crate_name(&o), Some("demo_pkg"));
        let mut bare = opts();
        bare.component_id = "nocrate".into();
        assert_eq!(component_type_path(&bare), None); // needs crate::module
    }

    /// phase-307 W1 — the shipping `nros::node!(Class)` shape: a declared class
    /// names the type directly, and the crate name is carried, not guessed from
    /// a component id that no longer contains it.
    #[test]
    fn declared_class_wins_over_the_positional_guess() {
        let mut o = opts();
        o.component_id = "fibonacci_client".into();
        o.class = Some("action_client_pkg::FibonacciClient".into());
        o.crate_name = Some("action_client_pkg".into());
        assert_eq!(
            component_type_path(&o).as_deref(),
            Some("action_client_pkg::FibonacciClient")
        );
        assert_eq!(crate_name(&o), Some("action_client_pkg"));
        let main = render_harness_main(&o).unwrap();
        assert!(main.contains(
            "record_node_metadata_seeded_watching_prose::<action_client_pkg::FibonacciClient>"
        ));
        let toml = render_harness_cargo_toml(&o).unwrap();
        assert!(toml.contains(
            "action_client_pkg = { path = \"/ws/src/demo_pkg\", package = \"action_client_pkg\" }"
        ));
    }

    /// A class without an explicit crate name still resolves: the class's own
    /// first segment IS the crate.
    #[test]
    fn crate_name_falls_back_to_the_class_head() {
        let mut o = opts();
        o.component_id = "talker".into();
        o.class = Some("talker_pkg::Talker".into());
        assert_eq!(crate_name(&o), Some("talker_pkg"));
    }

    #[test]
    fn harness_main_calls_record_and_serialize() {
        let main = render_harness_main(&opts()).unwrap();
        assert!(main.contains(
            "record_node_metadata_seeded_watching_prose::<demo_pkg::talker::Component>\
             (&mut recorder, &mut executor, SEEDS)"
        ));
        // No launch names it: an empty slice, the probe as before seeds.
        assert!(
            main.contains("const SEEDS: &[(&str, &str)] = &[\n];"),
            "{main}"
        );
        assert!(main.contains("SourceMetadataExport::new(\"demo_pkg\", \"talker\")"));
        assert!(main.contains(".executable(\"talker\")"));
        assert!(main.contains(".exported_symbol(\"nros_component_talker\")"));
        assert!(main.contains("to_source_metadata_json"));
        assert!(main.contains("/out/talker.metadata.json"));
    }

    /// Issue 0498 — the harness must write a temp sibling and RENAME, never
    /// `fs::write` the destination.
    ///
    /// Several fixture rows of one leaf sync concurrently and read this path,
    /// and `fs::write` truncates to zero before it fills — a reader in that
    /// window gets "EOF while parsing a value at line 1 column 0", which reads
    /// like a bug in this harness rather than a race.
    ///
    /// Asserted on the RENDERED text because that text is a string template:
    /// nothing type-checks it until a fixture build compiles the generated
    /// crate, which is minutes away and on someone else's machine.
    // phase-566 W4.
    /// The seeds D2 chose are baked into the harness as the literal slice a
    /// Rust entry bakes, each text escaped as a Rust string literal, so a
    /// value holding a quote or a backslash cannot break the harness source.
    #[test]
    fn harness_main_bakes_the_launch_seeds() {
        let mut o = opts();
        o.seeds = vec![
            ("ctrl_period_ms".into(), "20".into()),
            ("frame".into(), "\"base\\link\"".into()),
            ("gains".into(), "[1.0, 2.5]".into()),
        ];
        let main = render_harness_main(&o).unwrap();
        assert!(
            main.contains(
                "const SEEDS: &[(&str, &str)] = &[\n    (\"ctrl_period_ms\", \"20\"),\n    \
                 (\"frame\", \"\\\"base\\\\link\\\"\"),\n    \
                 (\"gains\", \"[1.0, 2.5]\"),\n];"
            ),
            "{main}"
        );
    }

    #[test]
    fn harness_main_writes_its_output_atomically() {
        let main = render_harness_main(&opts()).unwrap();
        assert!(
            main.contains("std::fs::rename(&tmp, out)"),
            "harness must rename into place:\n{main}"
        );
        assert!(
            !main.contains("std::fs::write(out,"),
            "harness must not truncate its destination:\n{main}"
        );
        // The temp is a SIBLING — rename(2) is atomic only within one
        // filesystem, so a temp in /tmp would silently degrade to a copy.
        assert!(
            main.contains("out.with_extension("),
            "temp must sit beside the destination:\n{main}"
        );
    }

    /// issue 0288 — the harness must build with `panic = "abort"`.
    ///
    /// A standalone example's lib is often `#![no_std]`, and a host target
    /// defaults to `panic = "unwind"`, which requires std:
    ///
    /// ```text
    /// error: unwinding panics are not supported without std
    /// ```
    ///
    /// That blocked host-probing those packages entirely, so their executor
    /// sizing fell back to the SystemModel's timer-blind bound. Asserted on the
    /// EMITTED manifest because that is the only place the setting exists —
    /// there is no type to hang it off, so nothing else would notice its
    /// removal.
    #[test]
    fn harness_cargo_toml_builds_with_panic_abort() {
        let toml = render_harness_cargo_toml(&opts()).expect("renders");
        assert!(
            toml.contains("[profile.dev]") && toml.contains("panic = \"abort\""),
            "harness must set panic=abort or a no_std component cannot be \
             host-probed:\n{toml}"
        );
    }

    /// The `[[bin]]` name a rendered harness manifest declares.
    fn bin_name(o: &MetadataBuildOptions) -> String {
        let toml: toml::Value = render_harness_cargo_toml(o).unwrap().parse().unwrap();
        toml["bin"][0]["name"].as_str().unwrap().to_string()
    }

    /// Issue 1904 — every harness that reaches one target dir shares one
    /// `<profile>/` uplift slot per `[[bin]]` name, and `cargo run` executes
    /// THAT path. Two workspaces both declaring a `talker` component shared
    /// `debug/probe-talker` (measured: nine `probe_talker-<hash>` binaries, one
    /// slot). The name must therefore be a function of the HARNESS, not of the
    /// component id — and stable, or every sync relinks.
    #[test]
    fn probe_bin_name_is_unique_per_harness_not_per_component() {
        let ws = |dir: &str| MetadataBuildOptions {
            harness_dir: PathBuf::from(dir),
            ..opts()
        };
        let a = ws("/ck/examples/workspaces/rust/build/nros-metadata/metadata-probe/talker");
        let b = ws("/ck/examples/workspaces/mixed/build/nros-metadata/metadata-probe/talker");
        assert_eq!(
            a.component_id, b.component_id,
            "same component id in two workspaces"
        );
        assert_ne!(
            bin_name(&a),
            bin_name(&b),
            "two harnesses sharing a target dir must not share an uplift slot"
        );
        assert_eq!(bin_name(&a), bin_name(&a.clone()), "stable for one harness");
        assert!(
            bin_name(&a).starts_with("probe-demo_pkg__talker-"),
            "{}",
            bin_name(&a)
        );
    }

    /// Issue 1904 — under an `NROS_BUILD_ROOT` two checkouts would otherwise
    /// share both probe dirs (the Rust target dir and the Corrosion root). A
    /// root no checkout owns, or one a DIFFERENT checkout owns, is scoped to
    /// this checkout; a root inside this checkout, and the default (no
    /// `NROS_BUILD_ROOT`), are unchanged.
    #[test]
    fn shared_probe_dir_is_checkout_scoped_under_a_foreign_build_root() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = |name: &str| {
            let root = tmp.path().join(name);
            let marker = root.join(nros_build_paths::CHECKOUT_MARKER);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, "").unwrap();
            root.canonicalize().unwrap()
        };
        let (a, b) = (checkout("a"), checkout("b"));
        let dir = |ck: &Path, root: &Path| {
            let root = nros_build_paths::build_root_in(ck, Some(root.as_os_str()));
            shared_probe_dir_at(&root, "metadata-probe").unwrap()
        };

        // A root outside every checkout: one dir per checkout, both under it.
        let outside = tmp.path().canonicalize().unwrap().join("fast-volume");
        let (da, db) = (dir(&a, &outside), dir(&b, &outside));
        assert_ne!(da, db, "two checkouts must not share a probe dir");
        assert!(da.starts_with(&outside) && db.starts_with(&outside));
        assert_eq!(
            da,
            outside
                .join("checkouts")
                .join(nros_build_paths::checkout_scope_name(&a))
                .join("metadata-probe"),
            "the probe dir is the ONE build root's kind dir (issue 1921)"
        );

        // A root inside checkout `a`: unchanged for `a`, scoped for `b`.
        let in_a = a.join("build");
        assert_eq!(dir(&a, &in_a), in_a.join("metadata-probe"));
        assert_ne!(dir(&b, &in_a), in_a.join("metadata-probe"));

        // No NROS_BUILD_ROOT: rung (2), `<checkout>/build/<kind>`, as before.
        let default = nros_build_paths::build_root_in(&a, None);
        assert_eq!(
            shared_probe_dir_at(&default, "metadata-probe").unwrap(),
            a.join("build/metadata-probe")
        );
    }

    #[test]
    fn harness_cargo_toml_path_deps_nros_and_component() {
        let toml = render_harness_cargo_toml(&opts()).unwrap();
        assert!(
            toml.contains(
                "nros = { path = \"/nano-ros/packages/api/nros\", features = [\"alloc\", \"log\", \"rmw-cffi\", \"probe-descriptor-text\", \"probe-param-watch\"] }"
            )
        );
        assert!(
            toml.contains("demo_pkg = { path = \"/ws/src/demo_pkg\", package = \"demo_pkg\" }")
        );
    }

    /// A path dependency is looked up by PACKAGE name while the dep key must be
    /// the rustc-visible CRATE name — they differ for every hyphenated example
    /// (`qemu-rtic-action-client` → crate `qemu_rtic_action_client`), which used
    /// to fail "no matching package named `qemu_rtic_action_client` found".
    /// Cargo's `package = "…"` rename bridges the two.
    #[test]
    fn harness_cargo_toml_renames_hyphenated_component_packages() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"qemu-rtic-action-client\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();

        let mut o = opts();
        o.component_dir = dir.path().to_path_buf();
        o.crate_name = Some("qemu_rtic_action_client".into());
        let toml = render_harness_cargo_toml(&o).unwrap();
        assert!(
            toml.contains("qemu_rtic_action_client = { path =")
                && toml.contains("package = \"qemu-rtic-action-client\""),
            "dep must be keyed by crate name and renamed to the package, got:\n{toml}"
        );
    }

    #[test]
    fn harness_main_omits_optional_export_fields_when_absent() {
        let mut o = opts();
        o.executable = None;
        o.exported_symbol = None;
        let main = render_harness_main(&o).unwrap();
        assert!(main.contains("SourceMetadataExport::new(\"demo_pkg\", \"talker\");"));
        assert!(!main.contains(".executable("));
        assert!(!main.contains(".exported_symbol("));
    }
}
