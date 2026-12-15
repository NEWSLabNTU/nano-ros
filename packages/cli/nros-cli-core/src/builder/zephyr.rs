//! Zephyr overlay resolution (phase-383 W5, RFC-0065 D10).
//!
//! ## The correction this module exists to encode
//!
//! An earlier draft of RFC-0065 claimed that pointing `APPLICATION_CONFIG_DIR`
//! at a directory "preserves Zephyr's own `boards/<board>.conf`
//! auto-discovery". **It does not.** Zephyr's `configuration_files.cmake` puts
//! every auto-discovery inside one guard:
//!
//! ```cmake
//! zephyr_get(CONF_FILE SYSBUILD LOCAL)
//! if(NOT DEFINED CONF_FILE)                       # <- only when UNSET
//!   zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}        KCONF CONF_FILE NAMES "prj.conf" … REQUIRED)
//!   zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}/socs   KCONF CONF_FILE QUALIFIERS …)
//!   zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}/boards KCONF CONF_FILE …)
//! ```
//!
//! So setting `CONF_FILE` **suppresses `boards/` and `socs/` discovery
//! entirely**. Both downstream projects had already hit it —
//! `nano-ros-rt-eval`'s justfile carries the note *"boards/<board>.conf does not
//! automerge under explicit -DCONF_FILE; pass the NSOS … overlay explicitly"* —
//! and our own zephyr entries pass `-DCONF_FILE="prj.conf;prj-zenoh.conf"`,
//! which means they are suppressing it today.
//!
//! **Therefore: this module emits `EXTRA_CONF_FILE`, never `CONF_FILE`.**
//! Extras are merged AFTER the discovered set, which is also the right
//! precedence — a later fragment overrides an earlier one.
//!
//! Zephyr then CACHES the discovered list, so on its own the first configure's
//! answer would stick to the build dir (issue 2374). The nano-ros module's
//! pre-Kconfig hook (`zephyr/cmake/nros_discovered_config.cmake`) drops a
//! discovered value before discovery runs, so leaving `CONF_FILE` unset keeps
//! discovery live on every configure, not only the first.
//!
//! ## Variants are Zephyr's own mechanism, not ours
//!
//! `prj_<buildtype>.conf` sets `CONF_FILE_BUILD_TYPE`, which then selects
//! `boards/<board>_<buildtype>.conf`. `autoware-safety-island`'s
//! `prj_actuation.conf` is already exactly this shape. So an image's `variant`
//! maps onto it (W5.c) rather than inventing a parallel axis — which would mean
//! two ways to say one thing, and this repository's most expensive defect class.
//!
//! ## sysbuild is detected, never declared
//!
//! Zephyr already decides how an application asks for a bootloader: a
//! `sysbuild.conf` carrying `SB_CONFIG_BOOTLOADER_MCUBOOT=y`. Its own source
//! comment reads *"sysbuild.conf is an optional file, because sysbuild is an
//! opt-in feature."* So presence IS the declaration and we invent no key (W5.d).
//!
//! Verified reachable through the external config dir by reading
//! `share/sysbuild/cmake/modules/sysbuild_kconfig.cmake` (Zephyr v3.7.0): it
//! resolves `sysbuild.conf` through `APPLICATION_CONFIG_DIR` and FORCEs that
//! variable into the cache so the images beneath inherit it.

use std::path::{Path, PathBuf};

use crate::orchestration::image::ImageBlock;

/// What `west build` must be told for one image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZephyrOverlays {
    /// `-DAPPLICATION_CONFIG_DIR=…` — where Zephyr takes `prj.conf`,
    /// `boards/<board>.conf` and `socs/*` from. `None` leaves Zephyr's default
    /// (the application directory).
    pub application_config_dir: Option<PathBuf>,
    /// `-DEXTRA_CONF_FILE=…` — the image's own fragments, in order.
    /// **Never `CONF_FILE`**; see the module docs.
    pub extra_conf_file: Vec<PathBuf>,
    /// `-DNROS_BOARD_CONF_FILE=…` — the board package's own fragments
    /// (`prj.conf`, `boards/<flat>.conf`), in order. The nano-ros module
    /// merges these AHEAD of the application's `CONF_FILE`
    /// (`zephyr/cmake/nros_board_conf_first.cmake`), so the application's
    /// `prj.conf` and `boards/<board>.conf` override its board. As extras they
    /// merged after the application and won.
    pub board_conf_file: Vec<PathBuf>,
    /// `-DNROS_BOARD_DTC_OVERLAY_FILE=…` — the board package's devicetree
    /// overlay (`boards/<flat>.overlay`). The nano-ros module applies it AHEAD
    /// of the application's own overlays, so the application overrides its
    /// board; as an `EXTRA_DTC_OVERLAY_FILE` entry it was applied after them
    /// and won.
    pub board_dtc_overlay_file: Vec<PathBuf>,
    /// `-DEXTRA_DTC_OVERLAY_FILE=…` — devicetree overlays, in order.
    pub extra_dtc_overlay_file: Vec<PathBuf>,
    /// `-DFILE_SUFFIX=…` from the image's `variant`, which drives Zephyr's own
    /// `prj_<variant>.conf` → `boards/<board>_<variant>.conf` chain.
    pub build_type: Option<String>,
    /// Whether `--sysbuild` is passed, from `sysbuild.conf`'s presence.
    pub sysbuild: bool,
    /// Issue 2864 -- where each of the image's own `os_config` fragments was
    /// found: `(name as written, path, rung)`, in order. For the build's
    /// report only; the rung is one of [`FragmentRung`].
    pub fragment_origins: Vec<(String, PathBuf, FragmentRung)>,
}

/// Issue 2864 -- which place an `os_config` fragment was found in
/// ([`resolve_fragment`]'s search order, RFC-0085 D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentRung {
    /// `<bringup>/boards/<board>/`.
    BoardConfig,
    /// The west application's directory.
    Application,
    /// The bringup (`system.toml`'s directory).
    Bringup,
}

impl FragmentRung {
    /// The words the build's report uses.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            FragmentRung::BoardConfig => "the bringup's board config directory",
            FragmentRung::Application => "the west application",
            FragmentRung::Bringup => "the bringup",
        }
    }
}

impl ZephyrOverlays {
    /// Issue 2679 -- append the image's rendered network fragment
    /// (`build/nros/net/<image>.conf`) LAST to `EXTRA_CONF_FILE`, after the
    /// board's and the image's own fragments, so its `NET_CONFIG_*` is the
    /// value Kconfig ends on. The image's fragments cannot contradict it (they
    /// are refused when they set one of its symbols); the board's base
    /// fragments may state a default, which it replaces.
    pub fn append_net_fragment(&mut self, path: PathBuf) {
        self.extra_conf_file.push(path);
    }
}

/// Devicetree overlay extensions, so a `conf` list can carry both kinds and
/// each reaches the right Zephyr variable.
const DTS_EXTENSIONS: &[&str] = &["overlay", "dts", "dtsi"];

/// Resolve the overlays for `image`, whose board config lives under
/// `bringup_dir/boards/<board>/`.
///
/// Missing files are an ERROR, not a silent skip: an overlay the user wrote and
/// mis-spelled is the difference between a working image and a silent `.bss`
/// overflow, and Zephyr will not complain about a fragment nobody passed it.
pub fn resolve(
    bringup_dir: &Path,
    board: &str,
    image: &ImageBlock,
) -> Result<ZephyrOverlays, String> {
    resolve_in(bringup_dir, None, board, image)
}

/// [`resolve`] with the west APPLICATION directory too.
///
/// issue 0892 / RFC-0085. `conf` fragments live beside the thing they configure,
/// and on Zephyr that is the APPLICATION — `src/zephyr_entry/prj-zenoh.conf`,
/// next to the `CMakeLists.txt` west is pointed at. Resolving only against the
/// bringup was the assumption that the bringup IS the app, which the west
/// driver's fix removed: a `conf = ["prj-zenoh.conf"]` on the image reported
///
/// ```text
/// conf fragment `prj-zenoh.conf` not found. Looked in:
///   …/src/demo_bringup/boards/native_sim_native_64/prj-zenoh.conf
///   …/src/demo_bringup/prj-zenoh.conf
/// ```
///
/// while the file sat in the entry package all along.
pub fn resolve_in(
    bringup_dir: &Path,
    app_dir: Option<&Path>,
    board: &str,
    image: &ImageBlock,
) -> Result<ZephyrOverlays, String> {
    let mut out = ZephyrOverlays::default();

    // The board's config directory. Zephyr takes prj.conf, boards/* and socs/*
    // from here once it is set — see the module docs for why we must NOT also
    // set CONF_FILE.
    let config_dir = bringup_dir.join("boards").join(sanitize_board(board));
    if config_dir.is_dir() {
        out.application_config_dir = Some(config_dir.clone());
        // W5.d — presence IS the declaration.
        out.sysbuild = config_dir.join("sysbuild.conf").is_file();
    }

    // W5.c — the image's variant is Zephyr's own build-type axis.
    out.build_type = image.variant.clone();

    // The image's own fragments (F3: per-image, not per-board — rt-eval builds
    // one app on one board twice, differing only here).
    for name in &image.os_fragments() {
        let (path, rung) = resolve_fragment(bringup_dir, app_dir, &config_dir, name)?;
        out.fragment_origins
            .push((name.clone(), path.clone(), rung));
        if is_devicetree(&path) {
            out.extra_dtc_overlay_file.push(path);
        } else {
            out.extra_conf_file.push(path);
        }
    }
    Ok(out)
}

/// Where a named fragment lives: beside the board config first, then relative
/// to the bringup package.
fn resolve_fragment(
    bringup_dir: &Path,
    app_dir: Option<&Path>,
    config_dir: &Path,
    name: &str,
) -> Result<(PathBuf, FragmentRung), String> {
    // Board config dir, then the application (where a Zephyr app keeps its own
    // `prj-*.conf`), then the bringup. The application rung is the one issue
    // 0892 needed: west is pointed at the entry package, and its fragments live
    // there. A higher rung overriding a lower one is the point (a board's or
    // an application's own copy of a shared fragment), so it is never refused;
    // the build reports which rung each fragment came from (issue 2864).
    let mut candidates = vec![(config_dir.join(name), FragmentRung::BoardConfig)];
    if let Some(app) = app_dir {
        candidates.push((app.join(name), FragmentRung::Application));
    }
    candidates.push((bringup_dir.join(name), FragmentRung::Bringup));
    for (c, rung) in &candidates {
        if c.is_file() {
            return Ok((c.clone(), *rung));
        }
    }
    Err(format!(
        "conf fragment `{name}` not found. Looked in:\n{}",
        candidates
            .iter()
            .map(|(c, _)| format!("  {}", c.display()))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

fn is_devicetree(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| DTS_EXTENSIONS.contains(&e))
}

/// A board id as a directory name.
///
/// Zephyr board strings carry slashes (`native_sim/native/64`), which cannot be
/// one directory component. `_` is the separator Zephyr's own per-board files
/// already use (`boards/native_sim_native_64.conf`). A board revision
/// (`s32z2xxdc2@D/s32z270/rtu0`) is not part of it, by the same rule as the
/// per-board file stem (`board_projection::flatten_board_id`, issue 2631):
/// keeping the `@D` named a directory no image author would write, so the
/// image's `boards/s32z2xxdc2_s32z270_rtu0/` fragments were never found
/// (issue 2811).
#[must_use]
pub fn sanitize_board(board: &str) -> String {
    crate::orchestration::board_projection::flatten_board_id(board)
}

/// The `-D` that names THIS checkout as the image's `nros` module — issue 1867.
///
/// The Rust spelling of `scripts/lib/zephyr-module.sh cmake-arg`. Since issue
/// 1258 the store workspace's manifest project holds only `west.yml`, so a
/// configuring `west build` that does not name a module gets none, and Kconfig
/// aborts on `undefined symbol NROS`. The value is the checkout ROOT (the
/// directory holding `zephyr/module.yml`), never `<root>/zephyr`, and it is
/// physical, as the shell helper's `pwd -P` is, so `nros_checkout_guard.cmake`
/// compares the same spelling the other builders pass.
#[must_use]
pub fn module_arg(nano_ros_root: &Path) -> String {
    image_module_arg(nano_ros_root, &[])
}

/// [`module_arg`] plus the image's own workspace modules
/// (`west_app::zephyr_module_dirs`), for an OWNED west entry whose
/// CMakeLists `nros build` cannot write into -- issue 2861. Physical paths,
/// nano-ros first, each once; `;` is CMake's list separator.
#[must_use]
pub fn image_module_arg(nano_ros_root: &Path, workspace_modules: &[std::path::PathBuf]) -> String {
    let phys = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut dirs = vec![phys(nano_ros_root)];
    for m in workspace_modules {
        let m = phys(m);
        if !dirs.contains(&m) {
            dirs.push(m);
        }
    }
    let joined: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    format!("-DZEPHYR_EXTRA_MODULES={}", joined.join(";"))
}

/// Render the overlays as `west build` arguments, appended after `--`.
#[must_use]
pub fn west_args(o: &ZephyrOverlays) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(dir) = &o.application_config_dir {
        a.push(format!("-DAPPLICATION_CONFIG_DIR={}", dir.display()));
    }
    if !o.board_conf_file.is_empty() {
        a.push(format!(
            "-DNROS_BOARD_CONF_FILE={}",
            join_semi(&o.board_conf_file)
        ));
    }
    if !o.extra_conf_file.is_empty() {
        a.push(format!(
            "-DEXTRA_CONF_FILE={}",
            join_semi(&o.extra_conf_file)
        ));
    }
    if !o.board_dtc_overlay_file.is_empty() {
        a.push(format!(
            "-DNROS_BOARD_DTC_OVERLAY_FILE={}",
            join_semi(&o.board_dtc_overlay_file)
        ));
    }
    if !o.extra_dtc_overlay_file.is_empty() {
        a.push(format!(
            "-DEXTRA_DTC_OVERLAY_FILE={}",
            join_semi(&o.extra_dtc_overlay_file)
        ));
    }
    if let Some(bt) = &o.build_type {
        a.push(format!("-DFILE_SUFFIX={bt}"));
    }
    a
}

/// How one `--`-passthrough token reaches west.
///
/// `west build` has TWO argument zones and our single `--` can only name one:
///
/// ```text
/// west build [WEST OPTIONS] <app> -- [CMAKE OPTIONS]
/// ```
///
/// Everything after our `--` used to go to the second zone unconditionally, so
/// `nros build img -- --pristine` reached cmake and failed as
/// `CMake Error: Unknown argument --pristine` — a message naming the wrong
/// tool, for a flag the user reasonably expected west to get.
///
/// The split is NOT a heuristic: the west zone is exactly what `west build
/// --help` lists, so this table is west's own grammar rather than a guess about
/// what a flag looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WestArgRoute {
    /// A `west build` option. `values` is how many following tokens belong to
    /// it, per west's own help.
    West { values: usize },
    /// `-p`/`--pristine`, whose value is OPTIONAL and drawn from a closed set —
    /// so the next token is consumed only when it is one of them.
    Pristine,
    /// A west option whose value nano-ros DERIVES, so accepting it here would
    /// let a flag silently disagree with the image. `.0` is what to set instead.
    Derived(&'static str),
    /// Anything else — a cmake option for the application.
    Cmake,
}

/// Route one flag. `--flag=value` is decided by the flag half and passed whole.
pub fn route_native_arg(tok: &str) -> WestArgRoute {
    let flag = tok.split('=').next().unwrap_or(tok);
    match flag {
        // Ours to decide: the image says it, so a flag saying otherwise is a
        // second source of truth for one fact.
        "-b" | "--board" => WestArgRoute::Derived("`board` on the image"),
        "--sysbuild" | "--no-sysbuild" => {
            WestArgRoute::Derived("the presence of a `sysbuild.conf` beside the application")
        }
        // West options taking one value.
        "-d" | "--build-dir" | "-t" | "--target" | "-T" | "--test-item" | "-o" | "--build-opt"
        | "--domain" | "-S" | "--snippet" | "--shield" => {
            // `--flag=value` already carries its value in the token.
            if tok.contains('=') {
                WestArgRoute::West { values: 0 }
            } else {
                WestArgRoute::West { values: 1 }
            }
        }
        // West options taking none.
        "-f" | "--force" | "-c" | "--cmake" | "--cmake-only" | "-n" | "--just-print"
        | "--dry-run" | "--recon" | "-h" | "--help" => WestArgRoute::West { values: 0 },
        "-p" | "--pristine" => {
            if tok.contains('=') {
                WestArgRoute::West { values: 0 }
            } else {
                WestArgRoute::Pristine
            }
        }
        _ => WestArgRoute::Cmake,
    }
}

/// The closed set `-p`/`--pristine` draws its optional value from.
const PRISTINE_VALUES: &[&str] = &["auto", "always", "never"];

/// Split `--` passthrough into (west-zone, cmake-zone).
///
/// Errors on a flag whose value the image already declares, naming the
/// declaration rather than accepting a second spelling of one fact.
pub fn split_native_args(args: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut west = Vec::new();
    let mut cmake = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let tok = &args[i];
        match route_native_arg(tok) {
            WestArgRoute::Derived(what) => {
                return Err(format!(
                    "`{tok}` is decided by the image, not by the command line.\n\
                     It comes from {what}.\n\n\
                     Change it there, so one build cannot disagree with the \
                     declaration it was resolved from."
                ));
            }
            WestArgRoute::West { values } => {
                west.push(tok.clone());
                for v in 1..=values {
                    if let Some(val) = args.get(i + v) {
                        west.push(val.clone());
                    }
                }
                i += 1 + values;
            }
            WestArgRoute::Pristine => {
                west.push(tok.clone());
                // Optional value: take the next token ONLY if it is one of the
                // three west accepts. Otherwise it is a cmake option that
                // happens to follow, and swallowing it would drop it silently.
                if let Some(next) = args.get(i + 1)
                    && PRISTINE_VALUES.contains(&next.as_str())
                {
                    west.push(next.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            WestArgRoute::Cmake => {
                cmake.push(tok.clone());
                i += 1;
            }
        }
    }
    Ok((west, cmake))
}

fn join_semi(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(";")
}

/// The toolchain a `west build` must be told about — issue 2147.
///
/// This is `nros_zephyr_toolchain_variant` + `nros_zephyr_sdk_env`
/// (`scripts/build/zephyr-toolchain.sh`, issues 0698 and 1811) for the CLI's
/// west road, which had neither: it set no variant, so CMake 4 failed every
/// SDK board at `FindZephyr-sdk.cmake:35`, and it pinned no SDK, so the build
/// took whichever SDK the CMake user registry ordered first. The shell file
/// explains both rules; this is the same ladder, rung for rung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZephyrToolchain {
    /// `ZEPHYR_TOOLCHAIN_VARIANT`. Always set, so the empty case never
    /// reaches Zephyr's unquoted `if()`.
    pub variant: String,
    /// `ZEPHYR_SDK_INSTALL_DIR`, for an SDK board whose pinned SDK was found.
    pub sdk: Option<PathBuf>,
}

/// What [`resolve_toolchain`] reads, passed in so it is testable without the
/// process environment, the store or `$HOME`.
#[derive(Debug, Default)]
pub struct ToolchainInputs<'a> {
    /// The caller's `ZEPHYR_TOOLCHAIN_VARIANT`, which wins.
    pub env_variant: Option<&'a str>,
    /// The caller's `ZEPHYR_SDK_INSTALL_DIR`, which wins at any version.
    pub env_sdk: Option<&'a Path>,
    /// Store roots of every `[tool.zephyr-sdk*]` entry, in index order.
    pub store: Vec<PathBuf>,
    /// The checkout this build reads, for the legacy in-checkout SDK.
    pub nano_ros_root: Option<&'a Path>,
    /// `$HOME`, for the CMake user package registry.
    pub home: Option<&'a Path>,
}

/// The CMake cache variable a west configure records its own command in
/// (issue 2281), as [`configure_digest`] of everything that went into it.
pub const WEST_CONFIGURE_DIGEST_VAR: &str = "NROS_WEST_CONFIGURE_SHA256";

/// A digest of a west handoff: the program, every argument, and the
/// environment it adds (sorted, so the order the planner added them in does
/// not count).
#[must_use]
pub fn configure_digest(h: &super::handoff::Handoff) -> String {
    use sha2::{Digest as _, Sha256};
    let mut d = Sha256::new();
    d.update(h.program.as_encoded_bytes());
    for a in &h.args {
        d.update([0]);
        d.update(a.as_encoded_bytes());
    }
    let mut env: Vec<_> = h.env.iter().collect();
    env.sort();
    for (k, v) in env {
        d.update([1]);
        d.update(k.as_encoded_bytes());
        d.update(b"=");
        d.update(v.as_encoded_bytes());
    }
    format!("{:x}", d.finalize())
}

/// Whether `build_dir` is a finished configure of exactly `digest`: it has a
/// `build.ninja`, and its `CMakeCache.txt` records the digest under
/// [`WEST_CONFIGURE_DIGEST_VAR`].
#[must_use]
pub fn configured_with(build_dir: &Path, digest: &str) -> bool {
    if !build_dir.join("build.ninja").is_file() {
        return false;
    }
    let Ok(cache) = std::fs::read_to_string(build_dir.join("CMakeCache.txt")) else {
        return false;
    };
    cache.lines().any(|l| {
        l.split_once('=').is_some_and(|(key, value)| {
            key.split(':').next() == Some(WEST_CONFIGURE_DIGEST_VAR) && value == digest
        })
    })
}

/// Configure a west build ONCE per distinct command (issue 2281).
///
/// `west build` re-runs CMake whenever it is handed CMake arguments, and
/// `nros build` always hands it some (the overlays, the module, the board's
/// facts). Zephyr's configure always touches
/// `misc/generated/syscalls_subdirs.trigger` (`subfolder_list.py`: "Always
/// touch trigger file to ensure json files are updated"), so every re-run
/// regenerated the syscall headers and relinked `zephyr.elf`: every `nros
/// build`, and every `nros run` (which builds first), relinked with no source
/// change.
///
/// So the command records its own digest in the cache
/// (`-DNROS_WEST_CONFIGURE_SHA256=`), and when `build_dir` is already a
/// finished configure of the same command the handoff becomes `cmake --build
/// <build_dir>`, which is what `west build` runs once it has decided not to
/// configure. The configure's own inputs (system.toml, the board files, the
/// resolve record, the CLI) are on `CMAKE_CONFIGURE_DEPENDS`, so ninja re-runs
/// CMake itself when one moves -- what a plain repeated `west build` relies
/// on too -- and a changed board, overlay, module or environment changes the
/// digest. `build_dir` is `None` when the caller named the dir or passed west
/// options of its own: those go to west, as before.
#[must_use]
pub fn configure_once(
    mut h: super::handoff::Handoff,
    build_dir: Option<&Path>,
) -> super::handoff::Handoff {
    let digest = configure_digest(&h);
    if !h.args.iter().any(|a| a == "--") {
        h.args.push("--".into());
    }
    h.args
        .push(format!("-D{WEST_CONFIGURE_DIGEST_VAR}={digest}").into());
    match build_dir {
        Some(dir) if configured_with(dir, &digest) => super::handoff::Handoff {
            program: "cmake".into(),
            args: vec!["--build".into(), dir.into()],
            configured_by: Some(Box::new(h.clone())),
            ..h
        },
        _ => h,
    }
}

fn is_native_sim(board: &str) -> bool {
    board.starts_with("native_sim")
}

/// `nros_zephyr_toolchain_variant`: the caller's, else `host` for native_sim,
/// else `zephyr`.
pub fn toolchain_variant(board: &str, env_variant: Option<&str>) -> String {
    match env_variant.filter(|v| !v.is_empty()) {
        Some(v) => v.to_string(),
        None if is_native_sim(board) => "host".to_string(),
        None => "zephyr".to_string(),
    }
}

/// True when `dir` is an SDK root of `version`: it exists and, where it
/// carries `sdk_version`, that file names `version` (`_nros_zephyr_sdk_is`).
/// The SDK root a caller's `ZEPHYR_SDK_INSTALL_DIR` names, or why it names
/// none.
///
/// Issue 3004 -- the rule `scripts/lib/zephyr-sdk.sh` and the Zephyr module
/// hook (`zephyr/cmake/nros_zephyr_sdk_dir.cmake`) also apply, rung for rung:
/// 1. `dir` is an SDK root (it holds `sdk_version`, or is named
///    `zephyr-sdk-*`);
/// 2. `dir/zephyr-sdk-<want>` exists (the parent spelling);
/// 3. exactly one `zephyr-sdk-*` child of `dir` holds `sdk_version` (the
///    store's `<version>/` directory, one level above the root).
///
/// Anything else is refused: a caller's SDK that resolves to nothing used to
/// be skipped here, and CMake, which reads the same variable, then took
/// another SDK from its registry without a word.
///
/// # Errors
///
/// `dir` is missing, or holds no SDK root this rule can choose.
pub fn callers_sdk(dir: &Path, want: &str) -> Result<PathBuf, String> {
    let named = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("zephyr-sdk-"));
    if dir.join("sdk_version").is_file() || (named && dir.is_dir()) {
        return Ok(dir.to_path_buf());
    }
    let pinned = dir.join(format!("zephyr-sdk-{want}"));
    if pinned.is_dir() {
        return Ok(pinned);
    }
    let mut roots: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|es| {
            es.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("zephyr-sdk-"))
                        && p.join("sdk_version").is_file()
                })
                .collect()
        })
        .unwrap_or_default();
    roots.sort();
    if roots.len() == 1 {
        return Ok(roots.remove(0));
    }
    let found = if !dir.is_dir() {
        "it does not exist".to_string()
    } else if roots.is_empty() {
        "it holds no `sdk_version`, and no `zephyr-sdk-*` directory below it does".to_string()
    } else {
        format!(
            "it holds no `sdk_version`, and {} `zephyr-sdk-*` directories below it do ({})",
            roots.len(),
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Err(format!(
        "ZEPHYR_SDK_INSTALL_DIR={} names no Zephyr SDK: {found}. Refusing rather \
         than letting the build take whichever SDK the CMake registry holds.\n\
         Remedy: set ZEPHYR_SDK_INSTALL_DIR to the SDK root itself, the directory \
         holding `sdk_version` (`nros locate tool zephyr-sdk` prints the pinned one), \
         or unset it.",
        dir.display()
    ))
}

fn sdk_is(dir: &Path, version: &str) -> bool {
    if !dir.is_dir() {
        return false;
    }
    match std::fs::read_to_string(dir.join("sdk_version")) {
        Ok(s) => s.trim() == version,
        Err(_) => true,
    }
}

/// `nros_zephyr_sdk_registered`: a CMake-registered SDK whose `sdk_version`
/// is exactly `version`. Only the version decides; the registry's own order
/// is what this exists to bypass.
fn sdk_registered(home: &Path, version: &str) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(home.join(".cmake/packages/Zephyr-sdk"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();
    entries.into_iter().find_map(|entry| {
        let text = std::fs::read_to_string(&entry).ok()?;
        let line = text.lines().next()?.trim().trim_end_matches('/');
        let root = Path::new(line.strip_suffix("/cmake").unwrap_or(line));
        let stated = std::fs::read_to_string(root.join("sdk_version")).ok()?;
        (stated.trim() == version).then(|| root.to_path_buf())
    })
}

/// Issue 2913 -- one board's GNU toolchain, as upstream states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardToolchain {
    /// The board's `arch:` in Zephyr's own board YAML (`arm64`).
    pub arch: String,
    /// The SDK's `CROSS_COMPILE_TARGET_<arch>` (`aarch64-zephyr-elf`).
    pub toolchain: String,
}

impl BoardToolchain {
    /// The refusal for an SDK that lacks this toolchain, with the one command
    /// that fetches it into that SDK. The SDK's own `setup.sh -t` is
    /// idempotent and is what the index's `post_install` runs.
    pub fn refusal(&self, board: &str, sdk: &Path) -> String {
        format!(
            "board `{board}` (arch {arch}) builds with the `{tc}` toolchain, and the \
             Zephyr SDK at {sdk} does not have it. Zephyr SDK 1.0 and later fetch each \
             toolchain separately, and this one was never fetched.\n\
             Remedy: {sdk}/setup.sh -t {tc}",
            arch = self.arch,
            tc = self.toolchain,
            sdk = sdk.display(),
        )
    }
}

/// What [`board_toolchain_check`] could establish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolchainCheck {
    /// The SDK holds the board's toolchain.
    Present(BoardToolchain),
    /// The SDK does not hold it.
    Missing(BoardToolchain),
    /// No answer: the board's YAML is not in this Zephyr tree (an out-of-tree
    /// board root), it states no `arch:`, or the SDK's table names none for it
    /// (or names one only through a CMake variable, as xtensa does). Nothing is
    /// refused on a question that could not be asked.
    Unknown,
}

/// Issue 2913 -- does the SDK at `sdk` hold the GNU toolchain `board` needs?
///
/// Both halves come from upstream's own data, never from a table here: the
/// board's `arch:` from `<zephyr_base>/boards/**/<board with / as _>.yaml`
/// (hwmv2 names the file after the full board target), and the toolchain for
/// that arch from the SDK's `cmake/zephyr[/gnu]/target.cmake`. Where that file
/// sets one arch twice behind a Kconfig `if()` (`arm`, `arc`), the LAST
/// setting is the default arm, which is the right answer for `arm` (64-bit Arm
/// is its own arch, `arm64`). The toolchain is looked for under both SDK
/// layouts: `<sdk>/<tc>` (0.16.x) and `<sdk>/gnu/<tc>` (1.0.x).
pub fn board_toolchain_check(zephyr_base: &Path, sdk: &Path, board: &str) -> ToolchainCheck {
    let Some(arch) = board_arch(zephyr_base, board) else {
        return ToolchainCheck::Unknown;
    };
    let Some(toolchain) = sdk_toolchain_for_arch(sdk, &arch) else {
        return ToolchainCheck::Unknown;
    };
    let gcc = format!("{toolchain}-gcc");
    let present = [sdk.join(&toolchain), sdk.join("gnu").join(&toolchain)]
        .iter()
        .any(|d| d.join("bin").join(&gcc).is_file());
    let t = BoardToolchain { arch, toolchain };
    if present {
        ToolchainCheck::Present(t)
    } else {
        ToolchainCheck::Missing(t)
    }
}

/// The `arch:` of `board`'s YAML in the Zephyr tree, if the tree has one.
fn board_arch(zephyr_base: &Path, board: &str) -> Option<String> {
    if board.is_empty() || board.contains("//") {
        return None;
    }
    let file = format!("{}.yaml", board.trim_end_matches('/').replace('/', "_"));
    let mut stack = vec![(zephyr_base.join("boards"), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    stack.push((p, depth + 1));
                }
            } else if p.file_name().and_then(|n| n.to_str()) == Some(file.as_str()) {
                let text = std::fs::read_to_string(&p).ok()?;
                return text.lines().find_map(|l| {
                    let v = l.strip_prefix("arch:")?.trim();
                    (!v.is_empty()).then(|| v.to_string())
                });
            }
        }
    }
    None
}

/// The SDK's `CROSS_COMPILE_TARGET_<arch>`, the last one it sets.
fn sdk_toolchain_for_arch(sdk: &Path, arch: &str) -> Option<String> {
    let text = ["cmake/zephyr/gnu/target.cmake", "cmake/zephyr/target.cmake"]
        .iter()
        .find_map(|f| std::fs::read_to_string(sdk.join(f)).ok())?;
    let key = format!("CROSS_COMPILE_TARGET_{arch}");
    text.lines()
        .rev()
        .find_map(|l| {
            let rest = l.trim().strip_prefix("set(")?.strip_suffix(')')?;
            let mut it = rest.split_whitespace();
            (it.next()? == key).then(|| it.next().map(str::to_string))?
        })
        .filter(|t| !t.contains("${"))
}

/// The variant and SDK for `board` against the Zephyr tree `zephyr_base`.
///
/// `Err` is the refusal for an SDK board whose pinned SDK is not installed,
/// never a fall-through to the registry's choice (issue 1811).
pub fn resolve_toolchain(
    board: &str,
    zephyr_base: &Path,
    inputs: &ToolchainInputs<'_>,
) -> Result<ZephyrToolchain, String> {
    let variant = toolchain_variant(board, inputs.env_variant);
    let done = |sdk: Option<PathBuf>| {
        // Issue 2913 -- an SDK of the pinned version is not yet an SDK that
        // HOLDS this board's toolchain: 1.0.x ships each toolchain as its own
        // download, and a missing one used to surface only at configure, as
        // "C compiler not found", naming neither the toolchain nor the fetch.
        if let Some(dir) = &sdk {
            if let ToolchainCheck::Missing(t) = board_toolchain_check(zephyr_base, dir, board) {
                return Err(t.refusal(board, dir));
            }
        }
        Ok(ZephyrToolchain {
            variant: variant.clone(),
            sdk,
        })
    };
    if variant != "zephyr" {
        return done(None);
    }
    let pin = zephyr_base.join("SDK_VERSION");
    let Some(want) = std::fs::read_to_string(&pin)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return done(None);
    };

    // 1. The caller's, at any version, under either spelling (the SDK, or
    //    its parent).
    if let Some(env) = inputs.env_sdk.filter(|p| !p.as_os_str().is_empty()) {
        return done(Some(callers_sdk(env, &want)?));
    }
    // 2. The store, 3. the legacy checkout copy, 4. the registry: each only
    //    at exactly the pinned version.
    let checkout = inputs.nano_ros_root.map(|r| {
        r.join("scripts/zephyr/sdk")
            .join(format!("zephyr-sdk-{want}"))
    });
    if let Some(found) = inputs
        .store
        .iter()
        .chain(checkout.iter())
        .find(|c| sdk_is(c, &want))
    {
        return done(Some(found.clone()));
    }
    if let Some(found) = inputs.home.and_then(|h| sdk_registered(h, &want)) {
        return done(Some(found));
    }
    if is_native_sim(board) {
        return done(None);
    }
    // Issue 2511 — an app with its own `board.cmake` names no board.
    let board_label = if board.is_empty() {
        "the board the app's board.cmake names".to_string()
    } else {
        format!("board `{board}`")
    };
    Err(format!(
        // issues 1811, 2147.
        "{board_label} builds with the Zephyr SDK, and this tree pins SDK {want} \
         ({}), which is not installed. Refusing rather than letting the build take \
         whichever SDK the CMake registry holds: on 3.7 a newer SDK fails in \
         Zephyr's own libc-hooks.c, and another checkout's is refused \
         by its checkout guard.\n\
         Remedy: just setup zephyr   (without --skip-sdk), or set \
         ZEPHYR_SDK_INSTALL_DIR to an SDK you mean to use.",
        pin.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    fn image(conf: &[&str]) -> ImageBlock {
        ImageBlock {
            board: Some("native_sim/native/64".to_string()),
            conf: conf.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_fragment_beside_the_application_resolves() {
        // issue 0892 / RFC-0085. A Zephyr app keeps its own `prj-*.conf` next
        // to the `CMakeLists.txt` west is pointed at, and once the west driver
        // stopped assuming the bringup IS the app, an image naming one of them
        // could no longer find it:
        //
        //   conf fragment `prj-zenoh.conf` not found. Looked in:
        //     …/src/demo_bringup/boards/native_sim_native_64/prj-zenoh.conf
        //     …/src/demo_bringup/prj-zenoh.conf
        //
        // while the file sat in `src/zephyr_entry/` the whole time. This is
        // the real shape: `examples/workspaces/rust` keeps all four
        // `prj-<rmw>.conf` in the entry package, and its hand-written
        // CMakeLists FATAL_ERRORs without one, so the workspace could not
        // build through `nros build` at all.
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("src/demo_bringup");
        let app = tmp.path().join("src/zephyr_entry");
        touch(&app.join("prj-zenoh.conf"));

        let o = resolve_in(
            &bringup,
            Some(&app),
            "native_sim/native/64",
            &image(&["prj-zenoh.conf"]),
        )
        .expect("a fragment beside the application resolves");
        assert_eq!(o.extra_conf_file, vec![app.join("prj-zenoh.conf")]);
    }

    #[test]
    fn the_board_config_dir_still_wins_over_the_application() {
        // Precedence is unchanged by the rung above: a board-specific
        // fragment is the more specific answer, and adding the application to
        // the search must not let a generic copy shadow it.
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("bringup");
        let app = tmp.path().join("app");
        let board_dir = bringup.join("boards/native_sim_native_64");
        touch(&board_dir.join("prj-zenoh.conf"));
        touch(&app.join("prj-zenoh.conf"));

        let o = resolve_in(
            &bringup,
            Some(&app),
            "native_sim/native/64",
            &image(&["prj-zenoh.conf"]),
        )
        .expect("resolves");
        assert_eq!(o.extra_conf_file, vec![board_dir.join("prj-zenoh.conf")]);
    }

    /// Issue 2864 -- by design, not refused: an owned entry's copy of a
    /// fragment overrides the bringup's (RFC-0085 D5), and the build says
    /// which rung each fragment came from. Deleting the application's copy
    /// falls back to the bringup's.
    #[test]
    fn each_fragment_reports_the_rung_it_was_found_in() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("src/demo_bringup");
        let app = tmp.path().join("src/zephyr_entry");
        touch(&bringup.join("prj-x.conf"));
        touch(&app.join("prj-x.conf"));
        touch(&bringup.join("prj-y.conf"));
        let img = image(&["prj-x.conf", "prj-y.conf"]);

        let o = resolve_in(&bringup, Some(&app), "native_sim/native/64", &img).expect("resolves");
        assert_eq!(
            o.fragment_origins,
            vec![
                (
                    "prj-x.conf".to_string(),
                    app.join("prj-x.conf"),
                    FragmentRung::Application
                ),
                (
                    "prj-y.conf".to_string(),
                    bringup.join("prj-y.conf"),
                    FragmentRung::Bringup
                ),
            ]
        );

        std::fs::remove_file(app.join("prj-x.conf")).unwrap();
        let o = resolve_in(&bringup, Some(&app), "native_sim/native/64", &img).expect("resolves");
        assert_eq!(o.fragment_origins[0].2, FragmentRung::Bringup);
        assert_eq!(o.extra_conf_file[0], bringup.join("prj-x.conf"));
    }

    #[test]
    fn a_missing_fragment_names_every_place_looked() {
        // The error is the whole diagnostic for this class — it is what turned
        // 0892's second layer from a guess into a two-minute fix — so it must
        // list the application rung too, not silently search it.
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("bringup");
        let app = tmp.path().join("app");
        std::fs::create_dir_all(&app).unwrap();

        let err = resolve_in(
            &bringup,
            Some(&app),
            "native_sim/native/64",
            &image(&["prj-zenoh.conf"]),
        )
        .expect_err("a fragment that exists nowhere is an error");
        assert!(err.contains(&app.display().to_string()), "{err}");
        assert!(err.contains(&bringup.display().to_string()), "{err}");
    }

    /// Issue 2679 -- the image's rendered network fragment is LAST in
    /// `EXTRA_CONF_FILE`, after the image's own fragments, so its
    /// `NET_CONFIG_*` is what Kconfig ends on. The board package's base
    /// fragment is not an extra at all: it rides
    /// `NROS_BOARD_CONF_FILE` and merges ahead of the application's
    /// CONF_FILE. The board network file itself (`.toml`) never reaches
    /// Zephyr.
    #[test]
    fn the_network_fragment_is_last_in_extra_conf_file() {
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/fvp_aemv8r_smp/prj-fvp-tap.conf"));
        let mut o = resolve(
            b,
            "fvp_aemv8r_smp",
            &image(&["net-fvp-tap.toml", "prj-fvp-tap.conf"]),
        )
        .expect("resolves");
        assert_eq!(
            o.extra_conf_file,
            vec![b.join("boards/fvp_aemv8r_smp/prj-fvp-tap.conf")],
            "the board network file is not a Kconfig fragment"
        );
        // What `nros build` does next: the board package's files, on their
        // own variable.
        let board_conf = b.join("board/prj.conf");
        o.board_conf_file = vec![board_conf.clone()];
        let net = b.join("build/nros/net/fvp-tap.conf");
        o.append_net_fragment(net.clone());
        let args = west_args(&o);
        let extra = args
            .iter()
            .find_map(|a| a.strip_prefix("-DEXTRA_CONF_FILE="))
            .expect("EXTRA_CONF_FILE");
        let parts: Vec<&str> = extra.split(';').collect();
        assert_eq!(parts.len(), 2, "{extra}");
        assert!(
            !extra.contains(&board_conf.display().to_string()),
            "{extra}"
        );
        assert_eq!(parts[1], net.display().to_string(), "{extra}");
        let board = args
            .iter()
            .find_map(|a| a.strip_prefix("-DNROS_BOARD_CONF_FILE="))
            .expect("NROS_BOARD_CONF_FILE");
        assert_eq!(board, board_conf.display().to_string());
    }

    #[test]
    fn never_emits_conf_file_only_extra_conf_file() {
        // THE correction. `CONF_FILE` suppresses Zephyr's boards/ and socs/
        // auto-discovery entirely; `EXTRA_CONF_FILE` merges after it.
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/native_sim_native_64/prj.conf"));
        touch(&b.join("boards/native_sim_native_64/prj-edf.conf"));

        let o = resolve(b, "native_sim/native/64", &image(&["prj-edf.conf"])).expect("resolves");
        let args = west_args(&o);
        let joined = args.join(" ");
        assert!(joined.contains("-DEXTRA_CONF_FILE="), "{joined}");
        assert!(
            !joined.contains("-DCONF_FILE="),
            "CONF_FILE suppresses boards/ and socs/ discovery: {joined}"
        );
    }

    #[test]
    fn the_board_config_dir_is_the_application_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/native_sim_native_64/prj.conf"));
        let o = resolve(b, "native_sim/native/64", &image(&[])).expect("resolves");
        assert_eq!(
            o.application_config_dir,
            Some(b.join("boards/native_sim_native_64"))
        );
    }

    #[test]
    fn a_slashed_board_id_becomes_one_directory_component() {
        // `native_sim/native/64` cannot be a directory name; `_` is the
        // separator Zephyr's own overlay filenames already use.
        assert_eq!(
            sanitize_board("native_sim/native/64"),
            "native_sim_native_64"
        );
        assert_eq!(sanitize_board("mps2-an385-freertos"), "mps2-an385-freertos");
        // Issue 2811 -- the revision drops out, as in the file stem.
        assert_eq!(
            sanitize_board("s32z2xxdc2@D/s32z270/rtu0"),
            "s32z2xxdc2_s32z270_rtu0"
        );
    }

    #[test]
    fn a_devicetree_overlay_reaches_the_dtc_variable_not_the_kconfig_one() {
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/native_sim_native_64/prj.conf"));
        touch(&b.join("boards/native_sim_native_64/extra.overlay"));
        touch(&b.join("boards/native_sim_native_64/prj-edf.conf"));

        let o = resolve(
            b,
            "native_sim/native/64",
            &image(&["prj-edf.conf", "extra.overlay"]),
        )
        .expect("resolves");
        assert_eq!(o.extra_conf_file.len(), 1, "{:?}", o.extra_conf_file);
        assert_eq!(
            o.extra_dtc_overlay_file.len(),
            1,
            "{:?}",
            o.extra_dtc_overlay_file
        );
        let joined = west_args(&o).join(" ");
        assert!(joined.contains("-DEXTRA_DTC_OVERLAY_FILE="), "{joined}");
    }

    #[test]
    fn fragments_keep_the_order_they_were_declared_in() {
        // Order is load-bearing: a later Zephyr fragment overrides an earlier
        // one, so the declared sequence IS the precedence.
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        let d = b.join("boards/native_sim_native_64");
        touch(&d.join("prj.conf"));
        touch(&d.join("a.conf"));
        touch(&d.join("b.conf"));

        let o = resolve(b, "native_sim/native/64", &image(&["a.conf", "b.conf"])).expect("ok");
        let joined = west_args(&o).join(" ");
        let a = joined.find("a.conf").unwrap();
        let bpos = joined.find("b.conf").unwrap();
        assert!(a < bpos, "declared order is the precedence: {joined}");
    }

    #[test]
    fn a_missing_fragment_is_an_error_naming_where_it_looked() {
        // Silent-skip is the wrong failure: Zephyr never complains about a
        // fragment nobody passed it, so a typo becomes a silently different
        // image.
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/native_sim_native_64/prj.conf"));
        let e = resolve(b, "native_sim/native/64", &image(&["prj-typo.conf"]))
            .expect_err("must refuse");
        assert!(e.contains("prj-typo.conf"), "{e}");
        assert!(e.contains("Looked in"), "says where it looked: {e}");
    }

    #[test]
    fn a_variant_becomes_zephyrs_own_build_type() {
        // W5.c — prj_<buildtype>.conf → CONF_FILE_BUILD_TYPE →
        // boards/<board>_<buildtype>.conf. ASI's prj_actuation.conf is already
        // this shape, so we map onto it rather than inventing an axis.
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        touch(&b.join("boards/native_sim_native_64/prj.conf"));
        let mut img = image(&[]);
        img.variant = Some("actuation".to_string());
        let o = resolve(b, "native_sim/native/64", &img).expect("resolves");
        assert_eq!(o.build_type.as_deref(), Some("actuation"));
        assert!(west_args(&o).join(" ").contains("-DFILE_SUFFIX=actuation"));
    }

    #[test]
    fn sysbuild_is_detected_from_the_file_never_declared() {
        // W5.d — Zephyr's own source: "sysbuild.conf is an optional file,
        // because sysbuild is an opt-in feature."
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        let d = b.join("boards/native_sim_native_64");
        touch(&d.join("prj.conf"));
        assert!(
            !resolve(b, "native_sim/native/64", &image(&[]))
                .unwrap()
                .sysbuild
        );

        touch(&d.join("sysbuild.conf"));
        assert!(
            resolve(b, "native_sim/native/64", &image(&[]))
                .unwrap()
                .sysbuild,
            "presence of sysbuild.conf IS the declaration"
        );
    }

    #[test]
    fn a_board_with_no_config_dir_resolves_to_zephyrs_defaults() {
        // Not an error: an application that needs no overlay is normal.
        let tmp = tempfile::tempdir().unwrap();
        let o = resolve(tmp.path(), "native_sim/native/64", &image(&[])).expect("resolves");
        assert!(o.application_config_dir.is_none());
        assert!(west_args(&o).is_empty());
    }
}

#[cfg(test)]
mod native_arg_routing_tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_string()).collect()
    }

    /// The case that motivated the split. `--pristine` reached cmake and died
    /// as `CMake Error: Unknown argument --pristine` — a real failure, but one
    /// that names cmake for a west flag, so the user learns nothing about the
    /// two zones.
    #[test]
    fn a_west_flag_goes_to_the_west_zone() {
        let (west, cmake) = split_native_args(&v(&["--pristine"])).expect("routes");
        assert_eq!(west, v(&["--pristine"]));
        assert!(cmake.is_empty());
    }

    /// …and a cmake option still goes where it always went.
    #[test]
    fn a_cmake_define_goes_to_the_cmake_zone() {
        let (west, cmake) = split_native_args(&v(&["-DMY_OPT=1"])).expect("routes");
        assert!(west.is_empty());
        assert_eq!(cmake, v(&["-DMY_OPT=1"]));
    }

    /// A value-taking west flag carries its value across with it. Leaving the
    /// value behind would send `run` to cmake as a stray positional.
    #[test]
    fn a_west_flag_takes_its_value_with_it() {
        let (west, cmake) = split_native_args(&v(&["-t", "run", "-DX=1"])).expect("routes");
        assert_eq!(west, v(&["-t", "run"]));
        assert_eq!(cmake, v(&["-DX=1"]));
    }

    /// `--flag=value` carries its own value, so nothing extra is consumed —
    /// otherwise the token after it would be swallowed.
    #[test]
    fn an_equals_form_consumes_nothing_extra() {
        let (west, cmake) = split_native_args(&v(&["--target=run", "-DX=1"])).expect("routes");
        assert_eq!(west, v(&["--target=run"]));
        assert_eq!(cmake, v(&["-DX=1"]));
    }

    /// `-p` takes an OPTIONAL value from a closed set. `-p always` is one
    /// flag-and-value; `-p -DX=1` is a flag and a cmake option, and swallowing
    /// the define would drop it with no message at all.
    #[test]
    fn pristine_consumes_only_a_value_west_would_accept() {
        let (west, cmake) = split_native_args(&v(&["-p", "always"])).expect("routes");
        assert_eq!(west, v(&["-p", "always"]));
        assert!(cmake.is_empty());

        let (west, cmake) = split_native_args(&v(&["-p", "-DX=1"])).expect("routes");
        assert_eq!(west, v(&["-p"]));
        assert_eq!(cmake, v(&["-DX=1"]));
    }

    /// A flag whose value the IMAGE declares is refused, not routed. Accepting
    /// `-b` would let one build disagree with the `board` it was resolved from,
    /// which is a second source of truth for one fact.
    #[test]
    fn a_flag_the_image_owns_is_refused_and_names_the_declaration() {
        let err = split_native_args(&v(&["-b", "qemu_cortex_m3"])).expect_err("refused");
        assert!(err.contains("`board` on the image"), "{err}");

        let err = split_native_args(&v(&["--sysbuild"])).expect_err("refused");
        assert!(err.contains("sysbuild.conf"), "{err}");
    }

    /// Nothing passed still means nothing added.
    #[test]
    fn an_empty_passthrough_is_two_empty_zones() {
        let (west, cmake) = split_native_args(&[]).expect("routes");
        assert!(west.is_empty() && cmake.is_empty());
    }
}

#[cfg(test)]
mod toolchain_tests {
    use super::*;

    /// A Zephyr tree pinning `version`, and an SDK root stating `version`.
    fn tree(dir: &Path, version: &str) -> PathBuf {
        let z = dir.join("zephyr");
        std::fs::create_dir_all(&z).unwrap();
        std::fs::write(z.join("SDK_VERSION"), format!("{version}\n")).unwrap();
        z
    }

    fn sdk(dir: &Path, version: &str) -> PathBuf {
        let root = dir.join(format!("zephyr-sdk-{version}"));
        std::fs::create_dir_all(root.join("cmake")).unwrap();
        std::fs::write(root.join("sdk_version"), version).unwrap();
        root
    }

    /// One `~/.cmake/packages/Zephyr-sdk/<name>` entry, as `setup.sh -c` writes.
    fn register(home: &Path, name: &str, root: &Path) {
        let reg = home.join(".cmake/packages/Zephyr-sdk");
        std::fs::create_dir_all(&reg).unwrap();
        std::fs::write(reg.join(name), format!("{}/cmake\n", root.display())).unwrap();
    }

    /// Issue 2913 -- a 1.0.x-shaped SDK holding only arm + x86_64: an arm64
    /// board is refused naming the toolchain and the fetch, an arm board is
    /// not, and a board the tree has no YAML for is not asked.
    #[test]
    fn an_sdk_without_the_boards_toolchain_is_refused_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let z = tree(tmp.path(), "1.0.1");
        let w = |p: &Path, t: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        w(
            &z.join("boards/qemu/cortex_a53/qemu_cortex_a53_qemu_cortex_a53_smp.yaml"),
            "identifier: qemu_cortex_a53/qemu_cortex_a53/smp\narch: arm64\n",
        );
        w(&z.join("boards/arm/mps2/mps2_an385.yaml"), "arch: arm\n");
        let s = sdk(&tmp.path().join("store"), "1.0.1");
        w(
            &s.join("cmake/zephyr/gnu/target.cmake"),
            "if(CONFIG_ARM64)\n  set(CROSS_COMPILE_TARGET_arm         aarch64-zephyr-elf)\n\
             else()\n  set(CROSS_COMPILE_TARGET_arm         arm-zephyr-eabi)\nendif()\n\
             set(CROSS_COMPILE_TARGET_arm64   aarch64-zephyr-elf)\n\
             set(CROSS_COMPILE_TARGET_xtensa   xtensa-${SOC_TOOLCHAIN_NAME}_zephyr-elf)\n",
        );
        w(&s.join("gnu/arm-zephyr-eabi/bin/arm-zephyr-eabi-gcc"), "");
        let inputs = ToolchainInputs {
            store: vec![s.clone()],
            ..Default::default()
        };

        let err =
            resolve_toolchain("qemu_cortex_a53/qemu_cortex_a53/smp", &z, &inputs).unwrap_err();
        assert!(err.contains("`aarch64-zephyr-elf`"), "{err}");
        assert!(err.contains("setup.sh -t aarch64-zephyr-elf"), "{err}");

        let t = resolve_toolchain("mps2/an385", &z, &inputs).unwrap();
        assert_eq!(t.sdk, Some(s.clone()));
        assert!(matches!(
            board_toolchain_check(&z, &s, "mps2/an385"),
            ToolchainCheck::Present(BoardToolchain { ref toolchain, .. }) if toolchain == "arm-zephyr-eabi"
        ));
        // Not in this tree (an out-of-tree board root): not asked.
        assert_eq!(
            board_toolchain_check(&z, &s, "my_board/my_soc"),
            ToolchainCheck::Unknown
        );
        // Once fetched, at either layout, it passes.
        w(&s.join("aarch64-zephyr-elf/bin/aarch64-zephyr-elf-gcc"), "");
        assert!(resolve_toolchain("qemu_cortex_a53/qemu_cortex_a53/smp", &z, &inputs).is_ok());
    }

    #[test]
    fn variant_is_never_empty_and_the_callers_wins() {
        assert_eq!(toolchain_variant("mps2/an385", None), "zephyr");
        assert_eq!(toolchain_variant("native_sim/native/64", None), "host");
        assert_eq!(toolchain_variant("mps2/an385", Some("")), "zephyr");
        assert_eq!(
            toolchain_variant("mps2/an385", Some("gnuarmemb")),
            "gnuarmemb"
        );
    }

    #[test]
    fn the_store_sdk_wins_over_a_foreign_checkouts_registration() {
        // Issue 2147's acceptance: the registry lists another checkout's SDK
        // of the SAME version first, and the build takes the store's.
        let tmp = tempfile::tempdir().unwrap();
        let z = tree(tmp.path(), "0.16.8");
        let store = sdk(&tmp.path().join("store"), "0.16.8");
        let foreign = sdk(&tmp.path().join("other-checkout"), "0.16.8");
        let home = tmp.path().join("home");
        register(&home, "0", &foreign);
        let inputs = ToolchainInputs {
            store: vec![store.clone()],
            home: Some(&home),
            ..Default::default()
        };
        let t = resolve_toolchain("mps2/an385", &z, &inputs).unwrap();
        assert_eq!(t.variant, "zephyr");
        assert_eq!(t.sdk, Some(store));
    }

    #[test]
    fn the_registry_answers_only_at_the_pinned_version() {
        let tmp = tempfile::tempdir().unwrap();
        let z = tree(tmp.path(), "0.16.8");
        let newer = sdk(&tmp.path().join("a"), "0.17.4");
        let pinned = sdk(&tmp.path().join("b"), "0.16.8");
        let home = tmp.path().join("home");
        register(&home, "0", &newer);
        register(&home, "1", &pinned);
        let inputs = ToolchainInputs {
            store: vec![tmp.path().join("absent")],
            home: Some(&home),
            ..Default::default()
        };
        let t = resolve_toolchain("mps2/an385", &z, &inputs).unwrap();
        assert_eq!(t.sdk, Some(pinned));
    }

    #[test]
    fn a_missing_pinned_sdk_is_a_refusal_for_an_sdk_board() {
        let tmp = tempfile::tempdir().unwrap();
        let z = tree(tmp.path(), "0.16.8");
        let home = tmp.path().join("home");
        register(&home, "0", &sdk(&tmp.path().join("a"), "0.17.4"));
        let inputs = ToolchainInputs {
            home: Some(&home),
            ..Default::default()
        };
        let err = resolve_toolchain("mps2/an385", &z, &inputs).unwrap_err();
        assert!(err.contains("pins SDK 0.16.8"), "{err}");
        // native_sim needs no SDK, whatever the variant says.
        let ok = ToolchainInputs {
            env_variant: Some("zephyr"),
            home: Some(&home),
            ..Default::default()
        };
        let t = resolve_toolchain("native_sim/native/64", &z, &ok).unwrap();
        assert_eq!(t.sdk, None);
    }

    /// Issue 3004 -- a fake store laid out both ways. The store nests the
    /// root one level below its version directory
    /// (`<v>/zephyr-sdk-<v>/sdk_version`); naming either level resolves to
    /// the root, and a directory that holds no SDK, or several, is refused
    /// with the path to set rather than skipped.
    #[test]
    fn a_callers_sdk_one_level_up_resolves_to_its_root_or_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let version_dir = tmp.path().join("sdk/zephyr-sdk/0.16.9");
        let root = sdk(&version_dir, "0.16.9");
        // The root itself, and the store's version directory above it.
        assert_eq!(callers_sdk(&root, "0.16.9").unwrap(), root);
        assert_eq!(callers_sdk(&version_dir, "0.16.9").unwrap(), root);
        // One level up names one SDK whatever the tree pins.
        assert_eq!(callers_sdk(&version_dir, "0.16.8").unwrap(), root);
        // Two levels up holds two version directories and no root: refused.
        sdk(&tmp.path().join("sdk/zephyr-sdk/0.16.8"), "0.16.8");
        let err = callers_sdk(&tmp.path().join("sdk/zephyr-sdk"), "0.16.9").unwrap_err();
        assert!(
            err.contains("no `zephyr-sdk-*` directory below it"),
            "{err}"
        );
        assert!(err.contains("nros locate tool zephyr-sdk"), "{err}");
        // A directory with several SDK roots below it: refused, naming them.
        let several = tmp.path().join("several");
        sdk(&several, "0.16.8");
        sdk(&several, "0.17.0");
        let err = callers_sdk(&several, "0.16.9").unwrap_err();
        assert!(err.contains("2 `zephyr-sdk-*` directories"), "{err}");
        // ... unless one of them is the pinned version.
        assert!(
            callers_sdk(&several, "0.16.8")
                .unwrap()
                .ends_with("zephyr-sdk-0.16.8")
        );
        // A path that does not exist is refused, not skipped for the store.
        let z = tree(tmp.path(), "0.16.9");
        let missing = tmp.path().join("nowhere");
        let inputs = ToolchainInputs {
            env_sdk: Some(&missing),
            store: vec![root.clone()],
            ..Default::default()
        };
        let err = resolve_toolchain("mps2/an385", &z, &inputs).unwrap_err();
        assert!(err.contains("it does not exist"), "{err}");
    }

    #[test]
    fn the_callers_sdk_wins_under_either_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let z = tree(tmp.path(), "0.16.8");
        let mine = sdk(&tmp.path().join("mine"), "0.17.4");
        let store = sdk(&tmp.path().join("store"), "0.16.8");
        for env in [mine.clone(), tmp.path().join("mine")] {
            let inputs = ToolchainInputs {
                env_sdk: Some(&env),
                store: vec![store.clone()],
                ..Default::default()
            };
            // Issue 3004 -- the parent spelling names exactly one SDK, so it
            // is that one at any version, as the root spelling is. It used to
            // join the PINNED version, miss, and fall to the store.
            assert_eq!(
                resolve_toolchain("mps2/an385", &z, &inputs).unwrap().sdk,
                Some(mine.clone())
            );
        }
    }
}

#[cfg(test)]
mod configure_once_tests {
    use super::{WEST_CONFIGURE_DIGEST_VAR, configure_digest, configure_once};
    use crate::builder::handoff::Handoff;

    fn west(board: &str) -> Handoff {
        Handoff::new(
            "west",
            ["build", "-b", board, "-d", "/b", "/app", "--", "-DX=1"],
        )
        .with_env("ZEPHYR_BASE", "/z")
    }

    /// Issue 2281 -- the first build of a command configures (west, with the
    /// command's digest recorded), a repeat of the SAME command in a finished
    /// configure builds it (`cmake --build`), and any change to the command
    /// or its environment configures again.
    #[test]
    fn a_repeated_west_command_builds_without_configuring_again() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();

        let first = configure_once(west("nucleo_f767zi"), Some(dir));
        assert_eq!(first.program, "west", "nothing configured yet");
        let digest = configure_digest(&west("nucleo_f767zi"));
        let rec = format!("-D{WEST_CONFIGURE_DIGEST_VAR}={digest}");
        assert_eq!(
            first.args.last().map(|a| a.to_string_lossy().into_owned()),
            Some(rec.clone()),
            "the digest rides the configure, in CMake's zone"
        );

        // What that configure leaves behind.
        std::fs::write(dir.join("build.ninja"), "").unwrap();
        std::fs::write(
            dir.join("CMakeCache.txt"),
            format!("// x\nBOARD:STRING=nucleo_f767zi\n{WEST_CONFIGURE_DIGEST_VAR}:UNINITIALIZED={digest}\n"),
        )
        .unwrap();

        let again = configure_once(west("nucleo_f767zi"), Some(dir));
        assert_eq!(again.program, "cmake");
        assert_eq!(
            again.args,
            vec![std::ffi::OsString::from("--build"), dir.into()]
        );
        assert_eq!(
            again.env,
            west("nucleo_f767zi").env,
            "the environment stays"
        );
        // GitHub #6770 -- the rebuild carries the west command it stands in
        // for, identical to the first plan, so `--dry-run` states the image's
        // plan whatever the build dir's state.
        assert_eq!(
            again.configured_by.as_deref(),
            Some(&first),
            "the replaced configure is the first plan, byte for byte"
        );
        assert!(first.configured_by.is_none());

        // A different board, environment, or a dir the caller owns: west.
        assert_eq!(
            configure_once(west("native_sim"), Some(dir)).program,
            "west"
        );
        let other_env = west("nucleo_f767zi").with_env("ZEPHYR_TOOLCHAIN_VARIANT", "zephyr");
        assert_eq!(configure_once(other_env, Some(dir)).program, "west");
        assert_eq!(configure_once(west("nucleo_f767zi"), None).program, "west");

        // A configure that never finished (no build.ninja) configures again.
        std::fs::remove_file(dir.join("build.ninja")).unwrap();
        assert_eq!(
            configure_once(west("nucleo_f767zi"), Some(dir)).program,
            "west"
        );
    }
}

/// The venv a Zephyr workspace carries for its own line, whether or not it
/// exists: `<workspace>/.venv312` (`scripts/build/zephyr-python.sh`'s
/// `nros_zephyr_workspace_venv`, one spelling).
pub fn workspace_venv(workspace: &Path) -> PathBuf {
    workspace.join(".venv312")
}

/// The oldest Python the tree at `zephyr_base` accepts: the
/// `PYTHON_MINIMUM_REQUIRED` its `cmake/modules/python.cmake` sets (3.10 on
/// the 3.7 line, 3.12 on 4.4). Read, never authored. `None` when the tree
/// states none.
pub fn python_floor(zephyr_base: &Path) -> Option<String> {
    let text = std::fs::read_to_string(zephyr_base.join("cmake/modules/python.cmake")).ok()?;
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("set(PYTHON_MINIMUM_REQUIRED")?;
        let v = rest.trim().trim_end_matches(')').trim();
        (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| v.to_string())
    })
}

/// The interpreter a `west build` against `zephyr_base` runs under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WestPython {
    /// Run west as `<python> -m west`, so west hands this interpreter to
    /// CMake as `WEST_PYTHON`: `NROS_PYTHON`, the workspace's venv, or the
    /// checkout's `scripts/zephyr/.venv`.
    Interpreter(PathBuf),
    /// The user's own `python3` on PATH is usable: run `west` by name, as
    /// before.
    Path,
    /// Nothing usable: no candidate imports west at the tree's floor.
    Unusable {
        floor: Option<String>,
        venv: PathBuf,
    },
}

/// #6093 -- `scripts/build/zephyr-python.sh`'s `nros_zephyr_python`, for the
/// `nros build` road. Order: `NROS_PYTHON` (wins, usable or not, as in the
/// shell), the workspace's `.venv312`, the checkout's `scripts/zephyr/.venv`,
/// then `python3` on PATH. A candidate is taken only when it imports west AND
/// is at least the tree's floor ([`python_floor`]): usability, never
/// presence. The floor is what serves both lines: a 3.10 system python3 that
/// imports west is passed over for the 4.4 tree and taken on 3.7.
///
/// Before this the road ran `west` by name, so whichever west came first on
/// PATH picked its interpreter: the system 3.10 on a 4.4 workspace, which
/// stopped at `find_package(Python3)` while the workspace's venv sat unused.
pub fn west_python(zephyr_base: &Path, nano_ros_root: Option<&Path>) -> WestPython {
    west_python_with(
        zephyr_base,
        nano_ros_root,
        std::env::var_os("NROS_PYTHON"),
        Path::new("python3"),
    )
}

/// [`west_python`] with its two environment reads as arguments: the
/// `NROS_PYTHON` value and the PATH `python3` to ask last.
fn west_python_with(
    zephyr_base: &Path,
    nano_ros_root: Option<&Path>,
    nros_python: Option<std::ffi::OsString>,
    path_python: &Path,
) -> WestPython {
    if let Some(py) = nros_python.filter(|v| !v.is_empty()) {
        return WestPython::Interpreter(PathBuf::from(py));
    }
    let workspace = zephyr_base.parent().unwrap_or(zephyr_base);
    let venv = workspace_venv(workspace);
    let floor = python_floor(zephyr_base);
    let usable = |py: &Path| python_is_usable(py, floor.as_deref());
    let mut owned = vec![venv.join("bin/python3")];
    if let Some(root) = nano_ros_root {
        owned.push(root.join("scripts/zephyr/.venv/bin/python3"));
    }
    if let Some(py) = owned.into_iter().find(|p| p.is_file() && usable(p)) {
        return WestPython::Interpreter(py);
    }
    if usable(path_python) {
        return WestPython::Path;
    }
    WestPython::Unusable { floor, venv }
}

/// Does `python` import west, at `floor` or newer?
fn python_is_usable(python: &Path, floor: Option<&str>) -> bool {
    const PROBE: &str = "import sys\nimport west\nfloor = sys.argv[1]\n\
        if floor:\n    want = tuple(int(x) for x in floor.split('.'))\n    \
        sys.exit(0 if sys.version_info[:len(want)] >= want else 1)\n";
    std::process::Command::new(python)
        .args(["-c", PROBE, floor.unwrap_or("")])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Where a west workspace holds zephyr-lang-rust: the `path:` nano-ros's own
/// manifests and the book's give it, and the one directory
/// `scripts/zephyr/cargo-features-patch.sh` edits. `nros setup board` asks it
/// whether the workspace holds the module (issue 2185); the configure-time
/// refusal of an unpatched one asks Zephyr's own `ZEPHYR_LANG_RUST_MODULE_DIR`.
#[must_use]
pub fn lang_rust_module_dir(workspace: &Path) -> PathBuf {
    workspace.join("modules").join("lang").join("rust")
}

/// Issue 2358 -- the west `projects:` entry that fetches zephyr-lang-rust into a
/// user's workspace, at the revision nano-ros pins for `zephyr_line`.
///
/// Read from the manifest that line's allowlist lives in
/// ([`ZEPHYR_MANIFEST_LINES`](crate::orchestration::sdk_index::ZEPHYR_MANIFEST_LINES):
/// `west.yml` for 3.7, `west-4.4.yml` for 4.4), so the revision has one home and
/// cannot drift from what nano-ros itself builds against. The entry carries a
/// full `url:` rather than `remote:`, because a user's manifest need not name
/// the `zephyrproject-rtos` remote, and its `path:` is the one
/// [`lang_rust_module_dir`] checks.
///
/// This replaced a hint naming a per-board `west-downstream.yml` fragment that
/// existed for one board only, by an absolute `self: import: file:` path west
/// 1.x refuses as malformed. A `projects:` entry is valid in any manifest.
///
/// `Err` names what could not be read: an unknown line, a missing manifest
/// (an installed SDK that ships none), or a manifest with no such project.
pub fn lang_rust_project_entry(nano_ros_root: &Path, zephyr_line: &str) -> Result<String, String> {
    use crate::orchestration::sdk_index::ZEPHYR_MANIFEST_LINES;
    let Some((_, file)) = ZEPHYR_MANIFEST_LINES
        .iter()
        .find(|(l, _)| *l == zephyr_line)
    else {
        let known: Vec<&str> = ZEPHYR_MANIFEST_LINES.iter().map(|(l, _)| *l).collect();
        return Err(format!(
            "nano-ros carries no Zephyr {zephyr_line} manifest (lines: {})",
            known.join(", ")
        ));
    };
    let path = nano_ros_root.join(file);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let doc: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let manifest = &doc["manifest"];
    let project = manifest["projects"]
        .as_sequence()
        .into_iter()
        .flatten()
        .find(|p| p["name"].as_str() == Some("zephyr-lang-rust"))
        .ok_or_else(|| format!("{} names no zephyr-lang-rust project", path.display()))?;
    let revision = project["revision"]
        .as_str()
        .ok_or_else(|| format!("{}: zephyr-lang-rust has no revision", path.display()))?;
    let url = match project["url"].as_str() {
        Some(u) => u.to_string(),
        None => {
            let remote = project["remote"]
                .as_str()
                .ok_or_else(|| format!("{}: zephyr-lang-rust has no remote", path.display()))?;
            let base = manifest["remotes"]
                .as_sequence()
                .into_iter()
                .flatten()
                .find(|r| r["name"].as_str() == Some(remote))
                .and_then(|r| r["url-base"].as_str())
                .ok_or_else(|| format!("{}: no url-base for remote `{remote}`", path.display()))?;
            format!("{}/zephyr-lang-rust", base.trim_end_matches('/'))
        }
    };
    Ok(format!(
        "    - name: zephyr-lang-rust\n      url: {url}\n      revision: {revision}\n      \
         path: modules/lang/rust"
    ))
}

/// Issue 2358 -- how to add zephyr-lang-rust to a workspace that lacks it, as
/// text a user can follow: the [`lang_rust_project_entry`] to paste under the
/// manifest's `projects:`, and the `west update` that fetches it. When the
/// entry cannot be read, the reason, and the module's name and path, so the
/// message still says what is missing.
#[must_use]
pub fn lang_rust_module_remedy(nano_ros_root: &Path, zephyr_line: &str) -> String {
    match lang_rust_project_entry(nano_ros_root, zephyr_line) {
        Ok(entry) => format!(
            "add this entry under `projects:` in your west manifest, then run \
             `west update zephyr-lang-rust`:\n{entry}"
        ),
        Err(why) => format!(
            "add the zephyr-lang-rust project (path `modules/lang/rust`) to your west \
             manifest and run `west update zephyr-lang-rust` ({why})"
        ),
    }
}

#[cfg(test)]
mod lang_rust_entry_tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// Issue 2358 -- the recipe names a revision nano-ros actually pins, and is
    /// a `projects:` entry: no fragment file, no absolute `self: import:` path.
    #[test]
    fn the_entry_is_a_projects_row_at_the_pinned_revision() {
        let root = repo_root();
        for (line, file) in crate::orchestration::sdk_index::ZEPHYR_MANIFEST_LINES {
            let entry = lang_rust_project_entry(&root, line).expect("entry");
            let manifest = std::fs::read_to_string(root.join(file)).unwrap();
            let rev = entry
                .lines()
                .find_map(|l| l.trim().strip_prefix("revision: "))
                .expect("a revision line");
            assert!(manifest.contains(rev), "{line}: {rev} is not {file}'s pin");
            assert!(entry.contains("path: modules/lang/rust"), "{entry}");
            assert!(
                entry.contains("url: https://github.com/zephyrproject-rtos/zephyr-lang-rust"),
                "{entry}"
            );
            assert!(!entry.contains("import"), "no import recipe: {entry}");
            assert!(!entry.contains("west-downstream"), "no fragment: {entry}");
            // Parses as the YAML a user pastes under `projects:`.
            let parsed: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&format!("projects:\n{entry}\n")).expect("valid YAML");
            assert_eq!(
                parsed["projects"][0]["path"].as_str(),
                Some("modules/lang/rust")
            );
        }
    }

    /// The two lines pin different revisions, so the line decides the answer.
    #[test]
    fn each_line_reads_its_own_manifest() {
        let root = repo_root();
        let a = lang_rust_project_entry(&root, "3.7").unwrap();
        let b = lang_rust_project_entry(&root, "4.4").unwrap();
        assert_ne!(a, b);
    }

    /// Negative controls: an unknown line, and an SDK root with no manifest,
    /// are named rather than answered with a guess.
    #[test]
    fn an_unknown_line_or_a_missing_manifest_is_an_error() {
        let err = lang_rust_project_entry(&repo_root(), "9.9").unwrap_err();
        assert!(err.contains("9.9"), "{err}");
        let empty = tempfile::tempdir().unwrap();
        let err = lang_rust_project_entry(empty.path(), "3.7").unwrap_err();
        assert!(err.contains("west.yml"), "{err}");
        let remedy = lang_rust_module_remedy(empty.path(), "3.7");
        assert!(remedy.contains("zephyr-lang-rust") && remedy.contains("modules/lang/rust"));
    }
}

#[cfg(test)]
mod west_python_tests {
    //! #6093 -- the interpreter the `nros build` road runs west under.
    use super::*;

    /// A Zephyr tree whose `python.cmake` states `floor`.
    fn tree(ws: &Path, floor: &str) -> PathBuf {
        let z = ws.join("zephyr");
        std::fs::create_dir_all(z.join("cmake/modules")).unwrap();
        std::fs::write(
            z.join("cmake/modules/python.cmake"),
            format!("# comment\nset(PYTHON_MINIMUM_REQUIRED {floor})\n"),
        )
        .unwrap();
        z
    }

    /// A fake interpreter at `path`: it answers the usability probe with the
    /// given exit status, whatever it is asked.
    fn interpreter(path: &Path, usable: bool) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        crate::test_support::write_executable_stub(
            path,
            &format!("#!/bin/sh\nexit {}\n", u8::from(!usable)),
        );
    }

    #[test]
    fn the_floor_is_read_from_the_tree() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            python_floor(&tree(t.path(), "3.12")).as_deref(),
            Some("3.12")
        );
        assert_eq!(python_floor(&t.path().join("nowhere")), None);
    }

    #[test]
    fn a_usable_workspace_venv_wins_over_the_path_python() {
        let t = tempfile::tempdir().unwrap();
        let z = tree(t.path(), "3.12");
        let venv_py = workspace_venv(t.path()).join("bin/python3");
        interpreter(&venv_py, true);
        let path_py = t.path().join("sys/python3");
        interpreter(&path_py, true);
        assert_eq!(
            west_python_with(&z, None, None, &path_py),
            WestPython::Interpreter(venv_py)
        );
    }

    #[test]
    fn without_a_usable_venv_a_usable_path_python_runs_west_by_name() {
        // The 3.7 line: no venv, the system python meets the floor.
        let t = tempfile::tempdir().unwrap();
        let z = tree(t.path(), "3.10");
        interpreter(&workspace_venv(t.path()).join("bin/python3"), false);
        let path_py = t.path().join("sys/python3");
        interpreter(&path_py, true);
        assert_eq!(west_python_with(&z, None, None, &path_py), WestPython::Path);
    }

    #[test]
    fn nothing_usable_at_the_floor_is_reported_with_the_venv_to_make() {
        // The issue's host: a 4.4 tree, no venv, a system python below 3.12.
        let t = tempfile::tempdir().unwrap();
        let z = tree(t.path(), "3.12");
        let path_py = t.path().join("sys/python3");
        interpreter(&path_py, false);
        assert_eq!(
            west_python_with(&z, None, None, &path_py),
            WestPython::Unusable {
                floor: Some("3.12".into()),
                venv: workspace_venv(t.path()),
            }
        );
    }

    #[test]
    fn nros_python_wins_unasked() {
        let t = tempfile::tempdir().unwrap();
        let z = tree(t.path(), "3.12");
        interpreter(&workspace_venv(t.path()).join("bin/python3"), true);
        assert_eq!(
            west_python_with(
                &z,
                None,
                Some("/opt/py/bin/python3".into()),
                Path::new("python3")
            ),
            WestPython::Interpreter("/opt/py/bin/python3".into())
        );
    }
}
