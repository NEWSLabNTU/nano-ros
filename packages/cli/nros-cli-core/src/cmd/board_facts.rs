//! phase-351 W5 — resolve one deploy's board FACTS + SITE config, as env lines.
//!
//! [RFC-0072](../../../../../docs/design/0072-rtos-integration-nano-ros-is-a-guest.md)
//! §5 splits board information into A (board facts, in the board package), B
//! (site config, in the user's `[board_config.<board>]`) and C (test harness).
//! W1–W4 gave both halves a home and a validity domain. This is DELIVERY: the
//! resolved pair, printed in one shape, for whoever is about to invoke cargo.
//!
//! **Why the invoker and not the leaf.** Cargo config is discovered from the
//! invocation CWD upward, and corrosion runs cargo from `workspace_toml_dir` —
//! so a leaf's own `.cargo/config.toml` is never read for a workspace member
//! (phase-349 W2.0 measured exactly this, and it is why the `NROS_BOARD_TOML`
//! row that wave added could not reach the members it was written for). The
//! process environment is the only carrier that crosses that boundary, and the
//! thing that owns it is whoever spawns cargo: cmake, a `just` recipe, or west.
//!
//! **One board per emission.** Exactly one board is active per configure — the
//! cmake side selects it with `if/elseif` on `NROS_BOARD` and the toolchain
//! file must precede `project()` — so this prints ONE deploy's facts, never a
//! table the caller has to index.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use clap::Args as ClapArgs;
use eyre::{Result, eyre};

use crate::orchestration::{
    board_descriptor::{BoardCatalog, BoardDescriptor},
    site_config::SiteConfig,
};
use nros_board_common::platform_config::PLATFORM_CONFIG_FILENAME;

#[derive(Debug, ClapArgs)]
pub struct BoardFactsArgs {
    /// Workspace (or bringup) dir to read `system.toml` from. Defaults to cwd.
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Deploy name to resolve. Defaults to the only one, or the one whose
    /// `board` matches `--board`.
    #[arg(long)]
    pub deploy: Option<String>,

    /// Board name, when the deploy is identified by its board rather than its
    /// key (what the cmake lane knows — `NROS_BOARD`).
    #[arg(long)]
    pub board: Option<String>,

    /// nano-ros SDK root holding `packages/boards`. Defaults to an upward
    /// search, then this `nros` binary's own SDK root.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// Check, don't print: the triple zephyr-lang-rust picked for this image.
    ///
    /// That is its `_rust_map_target`, from the Kconfig. Refused when the
    /// resolved board's `[board.zephyr] rust_target` names a different one.
    /// Prints no facts.
    // Issue 2204.
    #[arg(long)]
    pub rust_target: Option<String>,

    /// With `--rust-target`: the board the Zephyr build was configured for
    /// (`west build -b`, i.e. `${BOARD}${BOARD_QUALIFIERS}`). When it names a
    /// catalog board, that board's `rust_target` is the one checked, not the
    /// image's: a leaf that names the `zephyr` family is built for the
    /// concrete board `-b` picks.
    // Issue 2211.
    #[arg(long, requires = "rust_target")]
    pub zephyr_board: Option<String>,

    /// This configure is a host build of the bringup's components, not one of
    /// its images: answer with the host board's descriptor facts (`--board`,
    /// default `linux`) and never match an `[image.*]`. Refused with
    /// `--deploy`, which names an image, and for a board that is not a host
    /// board.
    // GitHub #5419: a board-only bringup's native configure.
    #[arg(long, conflicts_with = "deploy")]
    pub host_build: bool,
}

/// The board a `--host-build` answers for when the configure names none.
const HOST_BUILD_BOARD: &str = "linux";

/// `--host-build`: the facts of a host board alone, with no image and no site
/// block. Every image of the bringup is on another board, so matching one would
/// hand this build a cross board's SDK roots.
fn resolve_host_build(
    ws: &Path,
    root: &Path,
    board: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>> {
    let catalog = crate::cmd::board::catalog_for_dir(root, ws)?;
    let board = board.unwrap_or(HOST_BUILD_BOARD);
    let descriptor = resolve_board(&catalog, board)
        .ok_or_else(|| eyre!("{}", unresolved_board(&catalog, board)))?;
    if descriptor.platform != crate::orchestration::board_descriptor::PlatformKind::Posix {
        return Err(eyre!(
            "--host-build: board `{board}` is not a host board (its platform is not posix); \
             a host build of the components is built for the host"
        ));
    }
    resolve_one(
        &ws.display().to_string(),
        root,
        &catalog,
        "the host build",
        board,
        &BTreeMap::new(),
        env,
    )
}

/// Issue 2211 — which descriptor's `rust_target` a Zephyr configure is checked
/// against: the board `west build -b` named, when the catalog knows it (an image
/// naming the `zephyr` family is built for whichever concrete board `-b` picks,
/// and the family's own triple is native_sim's), else the image's board.
fn rust_target_board<'a>(
    catalog: &'a BoardCatalog,
    image_board: &str,
    zephyr_board: Option<&str>,
) -> Result<&'a BoardDescriptor> {
    if let Some(d) = zephyr_board.and_then(|zb| resolve_board(catalog, zb)) {
        return Ok(d);
    }
    resolve_board(catalog, image_board)
        .ok_or_else(|| eyre!("{}", unresolved_board(catalog, image_board)))
}

/// Issue 2204 — does `descriptor`'s `[board.zephyr] rust_target` disagree with
/// the triple the Zephyr build actually compiles a Rust image for?
///
/// The descriptor's triple is what `nros setup` installs and the preflight
/// checks for (issue 2151); zephyr-lang-rust derives the real one from the
/// Kconfig at build time, so the two are separate statements of one fact.
/// They can differ for a board whose FPU ABI is a Kconfig choice — an
/// RP2350's Cortex-M33 is `thumbv8m.main-none-eabihf` only with
/// `CONFIG_FP_HARDABI` — and nothing compared them, so a descriptor that
/// provisioned the wrong triple read as correct.
///
/// `None` when they agree, or when the descriptor states no triple (it then
/// makes no claim to check).
pub fn rust_target_disagreement(descriptor: &BoardDescriptor, picked: &str) -> Option<String> {
    let stated = descriptor.zephyr.as_ref()?.rust_target_for_host()?;
    if stated == picked {
        return None;
    }
    let board = descriptor.names.first().map(String::as_str).unwrap_or("?");
    let file = descriptor
        .source
        .as_deref()
        .unwrap_or("its nros-board.toml");
    Some(format!(
        "board `{board}` states `[board.zephyr] rust_target = \"{stated}\"` ({file}), \
         but zephyr-lang-rust compiles this image for `{picked}` (its \
         `_rust_map_target`, from this image's Kconfig — on Arm the CPU and \
         `CONFIG_FP_HARDABI`). The descriptor's triple is what `nros setup` \
         installs, so one of the two is wrong: correct `rust_target` (and \
         `[board.provisioning] rust_targets`) to `{picked}`, or change the \
         Kconfig so the image builds for `{stated}`."
    ))
}

/// The resolved facts, in emission order.
///
/// `BTreeMap` rather than a struct with named fields: the set is open (each
/// `sdk.*` and `config_files.*` key becomes its own variable) and every
/// consumer wants the same "export these" shape.
pub fn resolve(
    ws: &Path,
    nano_ros_root: &Path,
    deploy: Option<&str>,
    board: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>> {
    // Several blocks may be in scope when the caller named neither a deploy
    // nor a board. Two naming the SAME board can no longer disagree — the site
    // table is keyed by board (issue 0951) — so what survives here is the
    // genuinely ambiguous case: blocks on DIFFERENT boards, where answering
    // with either one would hand the build another board's SDK roots.
    // Issue 2637 -- the catalog `nros build` resolves against (the checkout's
    // boards, `$NROS_EXTRA_BOARD_PATH`, AND the workspace's own board
    // packages), loaded once by the one shared lookup.
    let catalog = crate::cmd::board::catalog_for_dir(nano_ros_root, ws)?;
    let (candidates, site, origin) = pick_deploys(ws, nano_ros_root, &catalog, deploy, board)?;
    let mut resolved: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    for (name, board) in &candidates {
        // Issue 2199 — a refusal about the BOARD belongs to every candidate on
        // that board, not to whichever one sorts first: naming one deploy read
        // as "this is the image being built" when nothing chose it.
        let label = candidates
            .iter()
            .filter(|(_, b)| b == board)
            .map(|(n, _)| format!("`{n}`"))
            .collect::<Vec<_>>();
        let label = match label.as_slice() {
            [one] => format!("deploy {one}"),
            many => format!("deploys {}", many.join(", ")),
        };
        let facts = resolve_one(&origin, nano_ros_root, &catalog, &label, board, &site, env)?;
        resolved.push((name.clone(), facts));
    }
    if let Some((first_name, first)) = resolved.first()
        && let Some((other_name, other)) = resolved.iter().find(|(_, f)| f != first)
    {
        let differing: Vec<String> = first
            .keys()
            .chain(other.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter(|k| first.get(*k) != other.get(*k))
            .cloned()
            .collect();
        return Err(eyre!(
            "deploys `{first_name}` and `{other_name}` resolve DIFFERENTLY ({}); \
             pass --deploy or --board to say which one this build is",
            differing.join(", ")
        ));
    }
    let mut out = resolved
        .into_iter()
        .next()
        .map(|(_, f)| f)
        .ok_or_else(|| eyre!("{}: no [image.*] blocks", ws.display()))?;
    // phase-400 W1 — platform packages in the USER's workspace.
    //
    // W1 says resolution is by name over a search path and that
    // `$NROS_PLATFORMS_DIR` "stops being the only way in". For an in-tree
    // platform it did: `default_search_path` carries `packages/platform`. For a
    // platform package in the user's own workspace it did NOT — nothing derived
    // the search path from the workspace, so such a package resolved only if a
    // human exported the variable by hand, and otherwise fell through to the
    // builtins with a warning.
    //
    // This is the seam that knows the workspace, so it is where the answer
    // belongs — the same way `NROS_BOARD_TOML` and `NROS_PLATFORM_NAME` are
    // handed down rather than rediscovered by every build script.
    //
    // A caller's own value comes FIRST: an explicit `--platforms-dir` is an
    // override and must keep outranking discovery.
    let roots = platforms_dir_entries(env("NROS_PLATFORMS_DIR").as_deref(), ws);
    if !roots.is_empty() {
        out.insert("NROS_PLATFORMS_DIR".into(), roots.join(":"));
    }
    Ok(out)
}

/// Do two spellings name the SAME board?
///
/// Compared by `names`, which is per-ENTRY, and NOT by `source`, which is the
/// descriptor FILE. `packages/boards/nros-board-nuttx/nros-board.toml` declares
/// two distinct boards — `qemu-armv7a-nuttx` and `rv-virt-nuttx` — so a
/// file-level compare answers "yes" for two boards that differ in ISA, and
/// `--board rv-virt-nuttx` silently resolves the arm board's facts. That is
/// the same collapse `check-site-config.py`'s alias map has to avoid, and it is
/// worth stating in both places: a directory is not a board.
fn same_board(a: &BoardDescriptor, b: &BoardDescriptor) -> bool {
    a.names == b.names
}

/// Find the `[board_config.<key>]` block that describes `descriptor`.
///
/// The key is matched by RESOLUTION, not by text: `resolve_board` is the same
/// rule `[deploy.*].board` and `[image.*].board` go through (issue 0606), so
/// every legal spelling of one board finds the same block. Two keys resolving
/// to one descriptor is an authoring mistake — it is the duplicate-fact shape
/// this table exists to remove — so it is refused rather than silently
/// order-dependent.
fn site_for_board<'a>(
    table: &'a BTreeMap<String, toml::Value>,
    catalog: &BoardCatalog,
    descriptor: &BoardDescriptor,
) -> Option<(&'a String, &'a toml::Value)> {
    table
        .iter()
        .find(|(key, _)| resolve_board(catalog, key).is_some_and(|d| same_board(d, descriptor)))
}

// GitHub #6895.
/// The image knobs `[board_config."<board>"]` states for an image on `board`
/// whose resolved RMW is `rmw`: `zenoh.connect_timeout_ms` from its
/// `connect_timeout_ms` key, or nothing.
///
/// The block is found as [`resolve_one`] finds it, through the catalog, so
/// every spelling of the board reaches it; with no catalog, or a board the
/// catalog does not hold, by the key's text. The block is parsed with the
/// one schema ([`SiteConfig`]), so an unknown key is refused here as on the
/// board-facts road, and the value is checked by the registry row the
/// image's own knob is checked by.
///
/// These are folded into the image's knobs UNDER what the
/// image and `[image_defaults]` state, where every road reads the image:
/// `crate::cmd::build::collect_images` (the workspace cargo and cmake roads
/// and their configure digest), the leaf cargo road
/// (`leaf_settings::resolve_image`), the Zephyr module hook
/// (`nros dev image leaf-system`) and `image_facts::image_knob_rows`. A
/// zenoh knob on an image of another RMW renders a row nothing reads and
/// moves its configure digest, so it is not folded there.
pub(crate) fn site_image_knobs(
    site_table: &BTreeMap<String, toml::Value>,
    catalog: Option<&BoardCatalog>,
    board: Option<&str>,
    rmw: Option<&str>,
    origin: &str,
) -> Result<BTreeMap<String, nros_orchestration_ir::leaf_system::KnobValue>> {
    use nros_orchestration_ir::leaf_system::KnobValue;
    let mut out = BTreeMap::new();
    let Some(board) = board else {
        return Ok(out);
    };
    let hit = match catalog.and_then(|c| resolve_board(c, board).map(|d| (c, d))) {
        Some((c, d)) => site_for_board(site_table, c, d),
        None => site_table.get_key_value(board),
    };
    let Some((key, value)) = hit else {
        return Ok(out);
    };
    let section = format!("board_config.{key}");
    let site = SiteConfig::from_value(value, &section, origin)?;
    // The ladder's last rung (`SystemToml::resolved_rmw`): no RMW, or an
    // empty one (undeclared), is zenoh. Callers pass the RMW resolved over
    // image, `[image_defaults]` and `[system]`.
    if rmw.filter(|r| !r.is_empty()).unwrap_or("zenoh") != "zenoh" {
        return Ok(out);
    }
    if let Some(ms) = site.connect_timeout_ms {
        let v = KnobValue::Int(ms);
        crate::cmd::leaf_settings::knob_env_row(
            &section,
            crate::orchestration::site_config::CONNECT_TIMEOUT_KNOB,
            &v,
        )
        .map_err(|e| eyre!("{origin}: `[board_config.\"{key}\"] connect_timeout_ms`: {e}"))?;
        out.insert(
            crate::orchestration::site_config::CONNECT_TIMEOUT_KNOB.to_string(),
            v,
        );
    }
    Ok(out)
}

// GitHub #6895.
/// [`site_image_knobs`] folded into a leaf image's knobs (already the image's
/// over `[image_defaults]`'s), under them, from the `[board_config]` of the
/// `system.toml` the image was read from.
pub(crate) fn fold_leaf_site_knobs(
    leaf: &mut nros_orchestration_ir::leaf_system::LeafSystem,
    catalog: Option<&BoardCatalog>,
) -> Result<()> {
    let path = leaf.origin_path().to_path_buf();
    let Ok(raw) = nros_system_include::read_to_string(&path) else {
        // The reader that produced `leaf` read this file; a vanished one
        // states no site block.
        return Ok(());
    };
    let table: toml::Table = raw
        .parse()
        .map_err(|e| eyre!("parsing {}: {e}", path.display()))?;
    let Some(site_table) = table.get("board_config").and_then(|v| v.as_table()) else {
        return Ok(());
    };
    let site_table: BTreeMap<String, toml::Value> = site_table
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let site = site_image_knobs(
        &site_table,
        catalog,
        leaf.board.as_deref(),
        leaf.rmw.as_deref(),
        &path.display().to_string(),
    )?;
    for (k, v) in site {
        leaf.knobs.entry(k).or_insert(v);
    }
    Ok(())
}

fn resolve_one(
    origin: &str,
    nano_ros_root: &Path,
    catalog: &BoardCatalog,
    deploy_label: &str,
    board_name: &str,
    site_table: &BTreeMap<String, toml::Value>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>> {
    let board_name = board_name.to_string();

    let descriptor = resolve_board(catalog, &board_name).ok_or_else(|| {
        eyre!(
            "no board descriptor claims `{board_name}` ({deploy_label}). \
             Descriptors are matched by their `names` and by their directory \
             (`packages/boards/nros-board-<name>`); an out-of-tree board package is \
             reached through `$NROS_EXTRA_BOARD_PATH`."
        )
    })?;

    // The site block is keyed by BOARD (issue 0951), and a board has several
    // legal spellings — the descriptor's `names`, its directory, its
    // downstream framework id. Matching the key TEXTUALLY would make
    // `[board_config."qemu-armv7a-nsh"]` invisible to a build that spelled the
    // same board `qemu-armv7a-nuttx`, which is issue 0606 one table over. So
    // resolve both sides through the catalog and compare DESCRIPTORS.
    let (site_section, site) = match site_for_board(site_table, catalog, descriptor) {
        Some((key, value)) => {
            let section = format!("board_config.{key}");
            (
                section.clone(),
                SiteConfig::from_value(value, &section, origin)?,
            )
        }
        None => (format!("board_config.{board_name}"), SiteConfig::default()),
    };

    let mut out = BTreeMap::new();

    // The board rung itself (RFC-0049): the descriptor's own path, which is
    // what `nros-zpico-build` reads for per-board knob deltas. Delivered HERE
    // rather than from a leaf `[env]` row, which is what phase-351 W6 retires.
    if let Some(src) = descriptor.source.as_deref() {
        out.insert(
            "NROS_BOARD_TOML".into(),
            nano_ros_root.join(src).display().to_string(),
        );
    }
    out.insert("NROS_BOARD".into(), board_name.clone());

    // RFC-0135 D2 -- the board's type, which `nros::main!` reads before its
    // compiled-in table: a board package outside nano-ros states it once, in
    // its definition's `[board.entry] type`, and no table can hold it. The entry's cargo settings carry it, so no build script is
    // needed, and the macro names it through `option_env!` so a change
    // re-expands the entry.
    if let Some(ty) = board_crate_type(descriptor, nano_ros_root) {
        out.insert("NROS_BOARD_TYPE".into(), ty);
    }

    // phase-484 W2b (RFC-0103 D1) — the board's OWN `[env]` facts from its
    // `cargo_config` (RTOS port, config dirs): the generated cargo config
    // carries them on the `nros build` road, and this carries the SAME rows on
    // the cmake road, so a board states them once and both roads deliver them.
    // Before, the cmake road had only `just/sdk-env.just`'s one repo-wide
    // export, which was the right answer for exactly one board.
    for (key, value) in
        descriptor_env_rows(descriptor, nano_ros_root, env).map_err(|e| eyre!("{e}"))?
    {
        out.entry(key).or_insert(value);
    }

    // phase-400 W6 — the board's PLATFORM, by name.
    //
    // `nros-node` deliberately has no `platform-*` cargo feature (phase-248 C2:
    // the core executor is platform-agnostic and reaches the platform through
    // the vtable), so its build script cannot know which platform it is
    // compiling for — and without that it cannot resolve the platform rung of
    // the RFC-0049 knob ladder. The descriptor knows; this is the seam that has
    // already resolved it.
    //
    // A NAME, not a path: `NROS_PLATFORM_NAME`, not `NROS_PLATFORM`, because
    // cmake's `-DNROS_PLATFORM=cffi` names the platform LAYER, a different
    // axis, and one env var meaning two things is how they start disagreeing.
    out.insert(
        "NROS_PLATFORM_NAME".into(),
        descriptor.platform.kebab().to_string(),
    );

    // W4 — the netstack, validated against the board's declared domain. An
    // unsupported pair fails HERE, at the seam that knows both halves, rather
    // than as a link error inside a stack nobody selected. The FATAL_ERROR a
    // caller sees comes from `NanoRosBoardFacts.cmake`, which matches on this
    // error's text — so the call below is load-bearing even though its Ok value
    // is discarded.
    //
    // Issue 1063 — the RESOLVED VALUE is deliberately NOT emitted. It used to
    // become `NROS_NETSTACK`, which nothing ever read: the only plausible
    // consumer is a per-board cmake file, and those pick their stack directly
    // (`cmake/board/nano-ros-board-rv-virt-threadx.cmake` calls
    // `nros_threadx_build_netstack_netxduo` unconditionally) because a file
    // that is already per-board knows its own netstack. Emitting a value with
    // no reader is the declared-but-unread shape phase-349 named; the
    // validation is the half that does work, so it is the half that stays.
    descriptor
        .resolve_netstack(site.netstack.as_deref())
        .map_err(|e| eyre!("{e}"))?;

    for (name, raw) in &site.sdk {
        let r = site.interpolate(raw, &site_section, origin, env)?;
        out.insert(format!("NROS_SDK_{}", env_key(name)), r.value);
    }
    // phase-484 W3 (RFC-0103 D4) — every source tree the board needs, DERIVED:
    // the index's `[board.<name>]` lists them, and each is located through the
    // one ladder (`nros locate`). A project no longer restates
    // `sdk = { freertos = "{env:FREERTOS_DIR}" }` to get this — 81 such rows
    // said nothing the environment did not, and read it raw (no re-root). A
    // source not provisioned anywhere is emitted EMPTY, which is how a
    // consumer (`check-template-copy-out`) tells "absent" from "present".
    // A project's own `sdk` entry (a vendor tree under its own name) is kept.
    for (name, located) in board_sources(descriptor, nano_ros_root) {
        out.entry(format!("NROS_SDK_{}", env_key(&name)))
            .or_insert_with(|| located.unwrap_or_default());
    }
    for (role, raw) in &site.config_files {
        let r = site.interpolate(raw, &site_section, origin, env)?;
        out.insert(format!("NROS_CONFIG_FILE_{}", env_key(role)), r.value);
    }
    // #6046 -- the C include directories and defines every C build of the
    // image reads its RTOS headers with: the BOARD's `[board.c]` first, then
    // the project's site block, which can add to it. Joined with
    // BOARD_C_LIST_SEP, a byte neither a path nor a define value holds (`:`
    // and `;` both occur in them, and a cmake list cannot carry `;` at all,
    // issue 2200). Read by `nros_cc_flags::board_c_flags` (every cc-rs build)
    // and `nros_board_c_flags` (cmake). Before #6046 the site half was emitted
    // `;`-joined and read by nothing.
    let board = descriptor.names.first().map_or("", String::as_str);
    let board_c = descriptor.c.clone().unwrap_or_default();
    let mut dirs = Vec::new();
    for raw in &board_c.include_dirs {
        dirs.push(
            crate::builder::cargo_config::expand_env_tokens_in_value(raw, board, env)
                .map_err(|e| eyre!("[board.c] include_dirs: {e}"))?,
        );
    }
    for raw in &site.include_dirs {
        dirs.push(site.interpolate(raw, &site_section, origin, env)?.value);
    }
    if !dirs.is_empty() {
        out.insert(BOARD_C_INCLUDE_DIRS.into(), join_board_c(&dirs)?);
    }
    let defines: Vec<String> = board_c
        .defines
        .iter()
        .chain(&site.defines)
        .cloned()
        .collect();
    if !defines.is_empty() {
        out.insert(BOARD_C_DEFINES.into(), join_board_c(&defines)?);
    }
    for (key, raw) in &site.upload {
        let r = site.interpolate(raw, &site_section, origin, env)?;
        out.insert(format!("NROS_UPLOAD_{}", env_key(key)), r.value);
    }
    Ok(out)
}

/// #6046 -- the board-facts rows `[board.c]` and the site block's
/// `include_dirs` / `defines` travel in, and their separator. The readers
/// (`nros_cc_flags`, `cmake/NanoRosBoardFacts.cmake`) spell the same three.
pub const BOARD_C_INCLUDE_DIRS: &str = "NROS_INCLUDE_DIRS";
pub const BOARD_C_DEFINES: &str = "NROS_DEFINES";
pub const BOARD_C_LIST_SEP: char = '\u{1f}';

/// Join a `[board.c]` list, refusing an entry that holds the separator or
/// a newline (one board-facts row is one line).
fn join_board_c(items: &[String]) -> Result<String> {
    if let Some(bad) = items
        .iter()
        .find(|i| i.contains(BOARD_C_LIST_SEP) || i.contains('\n') || i.is_empty())
    {
        return Err(eyre!(
            "[board.c] / [board_config] entry {bad:?} is empty or holds a control character"
        ));
    }
    Ok(items.join(&BOARD_C_LIST_SEP.to_string()))
}

/// `freertos_plus_tcp` / `nuttx-apps` → FREERTOS_PLUS_TCP / NUTTX_APPS.
fn env_key(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .to_ascii_uppercase()
}

/// The index's source trees for `descriptor`'s board, each located —
/// `Err` when the ladder found it nowhere. Matched by the descriptor's names
/// and its directory (`nros-board-<key>`), like every other board lookup.
fn board_sources(
    descriptor: &BoardDescriptor,
    nano_ros_root: &Path,
) -> Vec<(String, std::result::Result<String, String>)> {
    let index_path = nano_ros_root.join("nros-sdk-index.toml");
    let Ok(index) = crate::orchestration::sdk_index::SdkIndex::load(&index_path) else {
        return Vec::new();
    };
    let dir_key = descriptor
        .source
        .as_deref()
        .and_then(|s| Path::new(s).parent())
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("nros-board-"))
        .map(str::to_string);
    let entry = descriptor
        .names
        .iter()
        .cloned()
        .chain(dir_key)
        .find_map(|k| index.board.get(&k));
    let Some(entry) = entry else {
        return Vec::new();
    };
    let mut names: Vec<&String> = entry.packages.iter().chain(&entry.build_sources).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|n| index.source.contains_key(n.as_str()))
        .map(|n| {
            let r = crate::cmd::locate::locate_source(&index, nano_ros_root, n)
                .map(|p| p.display().to_string());
            (n.clone(), r)
        })
        .collect()
}

/// The `[env]` rows of a board descriptor's `cargo_config`, `${workspace}`
/// resolved. A row is a string or `{ value = "…", … }`; `relative` is a
/// cargo-config spelling and means nothing to a process environment.
///
/// `force` does mean something, and the same thing on both roads (phase-517
/// W10): cargo applies a non-forced `[env]` row only when the variable is not
/// already in the environment, so a row this carries onto the cmake road —
/// where Corrosion's `cmake -E env` would otherwise OVERWRITE the variable — is
/// dropped when the environment already states it. That is what lets a board
/// name its default cross compiler (`CC_<triple>`) while a lane that resolved
/// a different one (`nros_riscv64_export_cc`) keeps its own on either road.
/// The board's `[board.entry] type`, if it states one (RFC-0135 D2).
fn board_crate_type(descriptor: &BoardDescriptor, _nano_ros_root: &Path) -> Option<String> {
    let ty = descriptor.entry.as_ref()?.board_type.as_deref()?.trim();
    (!ty.is_empty()).then(|| ty.to_string())
}

fn descriptor_env_rows(
    descriptor: &BoardDescriptor,
    nano_ros_root: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<(String, String)>, String> {
    // #6044 -- a `${env:NAME}` in a row is expanded here exactly as the cargo
    // road's `cargo_config::render` expands it, and refused the same way when
    // unset, so both roads deliver one value.
    let board = descriptor.names.first().map_or("", String::as_str);
    descriptor_env_rows_with(descriptor, nano_ros_root, |k| {
        env(k).is_some_and(|v| !v.is_empty())
    })
    .into_iter()
    .map(|(k, v)| {
        let v = crate::builder::cargo_config::expand_env_tokens_in_value(&v, board, env)?;
        Ok((k, v))
    })
    .collect()
}

fn descriptor_env_rows_with(
    descriptor: &BoardDescriptor,
    nano_ros_root: &Path,
    env_has: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let Some(text) = descriptor.cargo_config_rendered(nano_ros_root) else {
        return Vec::new();
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(env) = doc.get("env").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    env.iter()
        .filter_map(|(k, v)| {
            let (value, force) = match v {
                toml::Value::String(s) => (s.clone(), false),
                toml::Value::Table(t) => (
                    t.get("value")?.as_str()?.to_string(),
                    t.get("force")
                        .and_then(toml::Value::as_bool)
                        .unwrap_or(false),
                ),
                _ => return None,
            };
            if !force && env_has(k) {
                return None;
            }
            Some((k.clone(), value))
        })
        .collect()
}

/// Descriptor for a `[deploy.*].board` value — the catalog's ONE rule.
///
/// issue 0606: this used to carry its own `names`-then-directory fallback,
/// one of three such opinions in the tree. `BoardCatalog::resolve_deploy` owns
/// the rule now (names, then the directory alias, then the platform), so this
/// is a thin adapter that keeps the error shape callers expect.
pub fn resolve_board<'a>(catalog: &'a BoardCatalog, board: &str) -> Option<&'a BoardDescriptor> {
    match catalog.resolve_deploy(board) {
        crate::orchestration::board_descriptor::DeployResolution::Board(d) => Some(d),
        _ => None,
    }
}

/// Why `board` resolved to no descriptor: a retired key's replacement
/// (phase-500 W1 — `native` is `linux`), else the generic refusal. The callers
/// of [`resolve_board`] that refuse a miss share this text.
pub fn unresolved_board(catalog: &BoardCatalog, board: &str) -> String {
    nros_entry_lower::retired_board_key_hint(board).unwrap_or_else(|| {
        catalog
            .unknown_board(&format!("board key `{board}`"), board)
            .to_string()
    })
}

/// One candidate: the name it was selected by, and the board it resolves to.
///
/// A BOARD, not the whole block: since the site table became board-keyed
/// (issue 0951) the board is the only thing `resolve_one` needs, and carrying
/// the deploy block instead is what kept images invisible here — the board can
/// come from `[image.<id>]` just as well, and in a migrated workspace that is
/// the ONLY place it comes from.
type PickedDeploy = (String, String);

/// The picked deploys, the site table to resolve them against, and the file
/// that supplied both (for error text).
type Picked = (Vec<PickedDeploy>, BTreeMap<String, toml::Value>, String);

fn pick_deploys(
    ws: &Path,
    nano_ros_root: &Path,
    catalog: &BoardCatalog,
    deploy: Option<&str>,
    board: Option<&str>,
) -> Result<Picked> {
    // A standalone leaf states its deployment in the `system.toml` beside its
    // manifest (RFC-0098 D3) — the same file a bringup uses, so one read serves
    // both. The retired manifest keys this used to map (phase-445 W5) are
    // refused by the reader, naming the file to write.
    //
    // Issue 2199 — and the read's ANSWER is the leaf's image. A leaf builds ONE
    // image (exactly one `[image.*]`, or `[system] default_images`), and
    // `nros ws leaf-system` — which the Zephyr hook renders the image from —
    // applies that rule. This verb used to discard it and resolve EVERY image
    // the file declares, so a leaf with `xiao_serial` (its default) and
    // `xiao_cdc` was refused naming `xiao_cdc`, the first key in order, for a
    // build of `xiao_serial`. A configure that names a deploy or a board still
    // chooses for itself.
    let own = nros_orchestration_ir::leaf_system::read(ws).map_err(|e| eyre!(e))?;
    // A workspace ENTRY states no board of its own: the bringup image that
    // claims it does (`leaf_system::for_entry`, phase-445 W5). This is the
    // Zephyr lane's case — `NanoRosBoardFacts.cmake` points this verb at the
    // west APPLICATION dir, which is the entry package, not the bringup. Its
    // `[package.metadata.nros.entry] deploy` used to answer here.
    let claimed = if ws
        .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
        .is_file()
    {
        None
    } else {
        match crate::cmd::ws::cargo_package_name_of(&ws.join("Cargo.toml")) {
            Some(pkg) => crate::cmd::ws::workspace_entry_system(ws, &pkg)?,
            None => None,
        }
    };
    if let Some(leaf) = &claimed {
        let p = leaf.origin_path().to_path_buf();
        let raw = nros_system_include::read_to_string(&p)
            .map_err(|e| eyre!("reading {}: {e}", p.display()))?;
        let sys = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
            .map_err(|e| eyre!("parsing {}: {e}", p.display()))?;
        return pick_from(&p, &sys, Some(leaf), nano_ros_root, catalog, deploy, board);
    }
    let mut found = load_system_tomls(ws)?;
    if found.len() == 1 {
        let (p, sys) = found.remove(0);
        let own = own.as_ref().filter(|_| deploy.is_none() && board.is_none());
        return pick_from(&p, &sys, own, nano_ros_root, catalog, deploy, board);
    }
    let listed = found
        .iter()
        .map(|(p, _)| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if deploy.is_none() && board.is_none() {
        return Err(eyre!(
            "{}: {} bringups carry a system.toml; point --path at one: {listed}",
            ws.display(),
            found.len(),
        ));
    }
    // Issue 1811's sibling: a workspace with several bringups (realtime-c has
    // `demo_bringup` and `smp_bringup`) was refused even when the configure
    // named the image, so no board fact reached cargo and `zpico-sys`
    // panicked on `FREERTOS_PORT`. The named deploy or board picks the
    // bringup; it is still refused when it picks none or more than one.
    let mut hits = Vec::new();
    let mut misses = Vec::new();
    for (p, sys) in &found {
        match pick_from(p, sys, None, nano_ros_root, catalog, deploy, board) {
            Ok(picked) => hits.push(picked),
            Err(e) => misses.push(e.to_string()),
        }
    }
    let wanted = deploy
        .map(|d| format!("deploy `{d}`"))
        .or_else(|| board.map(|b| format!("board `{b}`")))
        .unwrap_or_default();
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => Err(eyre!(
            "{}: none of {} bringups has {wanted}: {}",
            ws.display(),
            found.len(),
            misses.join("; ")
        )),
        n => Err(eyre!(
            "{}: {n} bringups have {wanted}; point --path at one: {}",
            ws.display(),
            hits.iter()
                .map(|(_, _, o)| o.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// `pick_deploys` for one bringup's `system.toml`.
fn pick_from(
    path: &Path,
    system: &crate::orchestration::cargo_metadata_schema::SystemToml,
    claimed: Option<&nros_orchestration_ir::leaf_system::LeafSystem>,
    nano_ros_root: &Path,
    catalog: &BoardCatalog,
    deploy: Option<&str>,
    board: Option<&str>,
) -> Result<Picked> {
    let origin = path.display().to_string();
    // RFC-0103 D3 rung 3 — a `[sources]` key names a `[source.*]` row (or a
    // `[provided.*]` one, RFC-0144 D3), and a
    // misspelt one would be ignored by every reader (the ladder asks by NAME),
    // so it is refused here, on every configure, naming the rows that exist.
    if !system.sources.is_empty() || !system.tools.is_empty() {
        let index_path = nano_ros_root.join("nros-sdk-index.toml");
        if let Ok(index) = crate::orchestration::sdk_index::SdkIndex::load(&index_path) {
            let tables = [
                (
                    "sources",
                    "[source.*] or [provided.*]",
                    &system.sources,
                    index
                        .source
                        .keys()
                        .chain(index.provided.keys())
                        .collect::<Vec<_>>(),
                ),
                (
                    "tools",
                    "[tool.*]",
                    &system.tools,
                    index.tool.keys().collect::<Vec<_>>(),
                ),
            ];
            for (table, row, keys, known) in tables {
                for key in keys.keys() {
                    if !known.contains(&key) {
                        let known: Vec<&str> = known.iter().map(|s| s.as_str()).collect();
                        return Err(eyre!(
                            "{origin}: [{table}] names `{key}`, which is no {row} row in {} \
                             — known: {}",
                            index_path.display(),
                            known.join(", ")
                        ));
                    }
                }
            }
        }
    }
    let site = system.board_config.clone();
    // Candidates come from `[image.*]`, the only table that names a board
    // (`[deploy.*]` retired, phase-486 W8).
    let mut boards: BTreeMap<String, String> = BTreeMap::new();
    for name in system.image.keys() {
        if let Some(b) = system.image_for(name).and_then(|i| i.board) {
            boards.insert(name.clone(), b);
        }
    }
    // An entry's answer is its OWN image, not every image its bringup builds.
    if let Some(id) = claimed.and_then(|l| l.image.as_deref()) {
        boards.retain(|k, _| k == id);
    }

    let mut candidates: Vec<PickedDeploy> = boards.into_iter().collect();
    if let Some(want) = deploy {
        candidates.retain(|(k, _)| k == want);
        if candidates.is_empty() {
            return Err(eyre!(
                "{}: no [image.{want}] naming a board",
                path.display()
            ));
        }
    } else if let Some(want) = board {
        // Match by RESOLUTION, not by text. A board has several legal
        // spellings, and which one an author used is not a fact about the
        // build: `examples/workspaces/realtime-rust` writes `board =
        // "freertos"` on its image while cmake passes the directory spelling
        // `mps2-an385-freertos`, and `check-site-config` canonicalises both to
        // the same block. A textual compare here makes the gate and the
        // resolver disagree about which boards a workspace builds for — issue
        // 0606's failure, one table over.
        let wanted = resolve_board(catalog, want).map(|d| d.names.clone());
        candidates.retain(|(_, b)| {
            b == want
                || (wanted.is_some()
                    && resolve_board(catalog, b).map(|d| d.names.clone()) == wanted)
        });
        if candidates.is_empty() {
            return Err(eyre!(
                "{}: no [image.*] with board = \"{want}\" \
                 (matched through the board catalog, so every spelling of one \
                 board is tried)",
                path.display()
            ));
        }
    }
    if candidates.is_empty() {
        return Err(eyre!("{}: no [image.*] names a board", path.display()));
    }
    Ok((candidates, site, origin))
}

/// Every `system.toml` in scope: `<ws>/system.toml`, else each bringup's
/// ([`crate::fix::system_toml_paths`]).
fn load_system_tomls(
    ws: &Path,
) -> Result<
    Vec<(
        PathBuf,
        crate::orchestration::cargo_metadata_schema::SystemToml,
    )>,
> {
    let found = crate::fix::system_toml_paths(ws, &[])?;
    if found.is_empty() {
        return Err(eyre!(
            "no system.toml at {} or {}/src/*/", // source-root: message
            ws.display(),
            ws.display()
        ));
    }
    found
        .into_iter()
        .map(|path| {
            let raw = nros_system_include::read_to_string(&path)
                .map_err(|e| eyre!("read {}: {e}", path.display()))?;
            let system = toml::from_str(&raw).map_err(|e| eyre!("{}: {e}", path.display()))?;
            Ok((path, system))
        })
        .collect()
}

pub fn run(args: BoardFactsArgs) -> Result<()> {
    let ws = args
        .path
        .canonicalize()
        .map_err(|e| eyre!("{}: {e}", args.path.display()))?;
    // phase-447 A2 — the shared four-rung ladder (RFC-0099 D3).
    let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &ws)
        .ok_or_else(|| eyre!("{}", crate::orchestration::nano_ros_root::not_found_help()))?;

    let has_system = !crate::fix::system_toml_paths(&ws, &[])?.is_empty();
    // Issue 0941 — "this configure has no board facts to carry" is an ANSWER,
    // owned here and stated: exit 0, nothing on stdout, the reason on stderr.
    // Every other way this verb can fail is a nonzero exit, and the cmake arm
    // stops the configure on it. That is what lets the cmake side stop
    // pattern-matching the error TEXT, which is how both earlier hardenings
    // went wrong (`21be9c0684`, `5d9abbd376`).
    if args.host_build {
        // clap refuses the pair on the command line; a caller building the
        // args directly gets the same answer.
        if let Some(d) = &args.deploy {
            return Err(eyre!(
                "--host-build: --deploy {d} names an image, and a host build is none of them"
            ));
        }
        for (k, v) in resolve_host_build(&ws, &root, args.board.as_deref(), &|k| {
            std::env::var(k).ok()
        })? {
            println!("{k}={v}");
        }
        return Ok(());
    }
    if let Some(why) = nothing_to_carry(&ws, &root, has_system, &args)? {
        eprintln!("board-facts: nothing to carry -- {why}");
        return Ok(());
    }
    let facts = if has_system {
        resolve(
            &ws,
            &root,
            args.deploy.as_deref(),
            args.board.as_deref(),
            &|k| std::env::var(k).ok(),
        )?
    } else {
        // phase-484 W2b (RFC-0103 D1) — a leaf with no `system.toml` (a test
        // bin, a bench) still names its board: it depends on exactly one board
        // crate, and every descriptor records its `board_crate`. Derive the
        // board from that rather than ask the leaf to author it twice, and
        // answer with the descriptor's facts alone (there is no site block).
        let board = match args.board.clone() {
            Some(b) => b,
            // Issue 2229 — a named image with nothing here to state it: the
            // `system.toml` that declares it is somewhere else (a Zephyr
            // application names it with `NROS_IMAGE_SYSTEM_DIR`). Say that,
            // rather than fail reading a `Cargo.toml` nobody wrote.
            None if !ws.join("Cargo.toml").is_file() => {
                return Err(eyre!(
                    "{}: --deploy {} names an image, but this dir has no system.toml \
                     (nor src/*/system.toml) to declare it and no Cargo.toml naming a \
                     board crate -- resolve from the dir whose system.toml declares \
                     [image.{}]",
                    ws.display(),
                    args.deploy.as_deref().unwrap_or_default(),
                    args.deploy.as_deref().unwrap_or_default(),
                ));
            }
            // Issue 2224 — this was an `expect` claiming `nothing_to_carry`
            // had already answered the no-board-crate case. It answers it only
            // when NOTHING was named: with `--deploy` it returns early, so a
            // cargo dir on no catalogued board crate reached here and the verb
            // panicked mid-configure (a generated Zephyr entry did, from issue
            // 2199 until issue 2229 pointed cmake at its bringup). A named
            // image that cannot be resolved is the refusal 0941 asks for.
            None => board_of_cargo_leaf(&ws, &root)?.ok_or_else(|| {
                eyre!(
                    "{}: --deploy {} names an image, but this dir has no system.toml \
                     (nor src/*/system.toml) to declare it, and its Cargo.toml depends \
                     on no board crate the catalog knows -- resolve from the dir whose \
                     system.toml declares [image.{}], or pass --board",
                    ws.display(),
                    args.deploy.as_deref().unwrap_or_default(),
                    args.deploy.as_deref().unwrap_or_default(),
                )
            })?,
        };
        resolve_one(
            &ws.join("Cargo.toml").display().to_string(),
            &root,
            &crate::cmd::board::catalog_for_dir(&root, &ws)?,
            "the leaf's board crate",
            &board,
            &BTreeMap::new(),
            &|k| std::env::var(k).ok(),
        )?
    };
    if let Some(picked) = args.rust_target.as_deref() {
        let catalog = crate::cmd::board::catalog_for_dir(&root, &ws)?;
        let board = facts
            .get("NROS_BOARD")
            .ok_or_else(|| eyre!("board-facts: resolved no NROS_BOARD to check"))?;
        let descriptor = rust_target_board(&catalog, board, args.zephyr_board.as_deref())?;
        if let Some(why) = rust_target_disagreement(descriptor, picked) {
            return Err(eyre!(why));
        }
        return Ok(());
    }
    for (k, v) in facts {
        println!("{k}={v}");
    }
    Ok(())
}

/// Issue 0941 — the configures that LEGITIMATELY carry no board facts, as a
/// stated reason; `None` means this one must resolve (and any failure to is a
/// configure error). Enumerated from every caller of `nros_resolve_board_facts`
/// (2026-10-14), and deliberately short:
///
/// * nothing names a board and nothing states a deployment — a guest project
///   (`find_package(nano_ros)`, no `system.toml`, no `Cargo.toml`), or a cargo
///   dir that depends on no board crate (a host tool, a bench);
/// * a bringup that declares no `[image.*]` at all, asked for no image or
///   board — it builds nothing for a board (the orchestration test fixtures).
///
/// Anything that names a board or an image and cannot resolve it is NOT here.
fn nothing_to_carry(
    ws: &Path,
    root: &Path,
    has_system: bool,
    args: &BoardFactsArgs,
) -> Result<Option<String>> {
    if args.board.is_some() || args.deploy.is_some() {
        return Ok(None);
    }
    if has_system {
        let Ok(found) = load_system_tomls(ws) else {
            return Ok(None);
        };
        return Ok(found.iter().all(|(_, sys)| sys.image.is_empty()).then(|| {
            format!(
                "{}: no system.toml in scope declares an [image.*]",
                ws.display()
            )
        }));
    }
    if !ws.join("Cargo.toml").is_file() {
        return Ok(Some(format!(
            "{}: no system.toml and no Cargo.toml, so nothing names a board",
            ws.display()
        )));
    }
    Ok(board_of_cargo_leaf(ws, root)?
        .is_none()
        .then(|| format!("{}: its Cargo.toml depends on no board crate", ws.display())))
}

/// The board a `system.toml`-less cargo leaf builds for: the one board
/// descriptor whose `board_crate` the leaf's `Cargo.toml` depends on. `None`
/// when it depends on none — a host build, which has no board facts.
fn board_of_cargo_leaf(ws: &Path, root: &Path) -> Result<Option<String>> {
    let manifest = ws.join("Cargo.toml");
    let raw = std::fs::read_to_string(&manifest)
        .map_err(|e| eyre!("reading {}: {e}", manifest.display()))?;
    let doc: toml::Table =
        toml::from_str(&raw).map_err(|e| eyre!("{}: {e}", manifest.display()))?;
    let mut deps: Vec<String> = ["dependencies", "build-dependencies"]
        .iter()
        .filter_map(|t| doc.get(*t).and_then(toml::Value::as_table))
        .flat_map(|t| t.keys().cloned())
        .collect();
    // An owned entry still on its adapter's previous spelling
    // (`<entry>_nros_selection`, RFC-0071 D13) may name its board crate only
    // THROUGH that crate, so the board crate is one of the adapter's
    // dependencies. An entry whose image a bringup claims has no `system.toml`
    // of its own and is answered here.
    let selections: Vec<PathBuf> = doc
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.ends_with("_nros_selection"))
        .filter_map(|(_, v)| v.get("path").and_then(toml::Value::as_str))
        .map(|p| ws.join(p).join("Cargo.toml"))
        .collect();
    for sel in selections {
        if let Some(t) = std::fs::read_to_string(&sel)
            .ok()
            .and_then(|raw| toml::from_str::<toml::Table>(&raw).ok())
            .and_then(|d| {
                d.get("dependencies")
                    .and_then(toml::Value::as_table)
                    .cloned()
            })
        {
            deps.extend(t.keys().cloned());
        }
    }
    let deps: Vec<&str> = deps.iter().map(String::as_str).collect();
    let catalog = crate::cmd::board::catalog_for_dir(root, ws)?;
    let hits: Vec<&BoardDescriptor> = catalog
        .descriptors()
        .iter()
        .filter(|d| d.board_crate.as_deref().is_some_and(|c| deps.contains(&c)))
        .collect();
    match hits.as_slice() {
        // The first of its names that resolves back to THIS descriptor — a
        // short alias (`threadx`) can be claimed by another board too.
        [one] => one
            .names
            .iter()
            .find(|n| resolve_board(&catalog, n).is_some_and(|d| same_board(d, one)))
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                eyre!(
                    "no name of the board descriptor for `{:?}` resolves to it",
                    one.board_crate
                )
            }),
        [] => Ok(None),
        many => Err(eyre!(
            "{}: depends on {} board crates ({}) — pass --board",
            manifest.display(),
            many.len(),
            many.iter()
                .filter_map(|d| d.board_crate.as_deref())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The `$NROS_PLATFORMS_DIR` entries for a workspace: the caller's own value
/// first (an explicit root outranks discovery), then every directory in `ws`
/// that holds platform packages, each once.
///
/// Issue 2293 -- ONE derivation, read by the board facts a build is handed
/// and by `nros config explain`. The second reader used to build its own path
/// without the workspace, so it could not see a platform the build could.
pub(crate) fn platforms_dir_entries(env_value: Option<&str>, ws: &Path) -> Vec<String> {
    let mut roots: Vec<String> = env_value
        .map(|v| {
            v.split(':')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    for dir in workspace_platform_roots(ws) {
        let d = dir.display().to_string();
        if !roots.contains(&d) {
            roots.push(d);
        }
    }
    roots
}

/// Directories in `ws` that CONTAIN platform packages.
///
/// A platform descriptor lives at `<root>/<pkg>/nros-platform.toml`, so what
/// the search path wants is `<root>` — the same shape `packages/platform` has
/// in the tree.
///
/// Bounded and source-time (RFC-0071 D5): three levels is enough for
/// `<ws>/src/<pkg>/` and `<ws>/<pkg>/`, and the build outputs are skipped by
/// name because scanning them is pure cost — a workspace's `build/` and
/// `install/` hold copies of the very files this is looking for, and a copy
/// resolving as a platform is worse than not finding one.
fn workspace_platform_roots(ws: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    // The workspace and its `package_paths` (issue 3121's one root set). A
    // workspace whose `nros.toml` cannot be read is refused by the build's own
    // discovery; here it holds no platform.
    let mut stack: Vec<(std::path::PathBuf, u32)> = crate::cmd::ws::package_root_dirs(ws, &[], ws)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r, 0u32))
        .collect();
    while let Some((dir, depth)) = stack.pop() {
        if depth > 3 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut holds_platform = false;
        for e in entries.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name.starts_with('.')
                || matches!(name, "install" | "log")
                || crate::build_output::is_cargo_walk_output_dir(name)
            {
                continue;
            }
            if p.join(PLATFORM_CONFIG_FILENAME).is_file() {
                holds_platform = true;
            }
            stack.push((p, depth + 1));
        }
        if holds_platform && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 2204 — the descriptor's Zephyr Rust triple is checked against the
    /// one zephyr-lang-rust picked, and only a STATED triple is checked.
    #[test]
    fn a_zephyr_rust_target_disagreement_is_named() {
        let root = repo_root();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("in-tree catalog");
        let mps2 = resolve_board(&catalog, "mps2-an385-zephyr").expect("mps2-an385-zephyr");
        assert_eq!(rust_target_disagreement(mps2, "thumbv7m-none-eabi"), None);
        let why = rust_target_disagreement(mps2, "thumbv7em-none-eabi").expect("disagrees");
        assert!(
            why.contains("rust_target = \"thumbv7m-none-eabi\""),
            "{why}"
        );
        assert!(
            why.contains("compiles this image for `thumbv7em-none-eabi`"),
            "{why}"
        );
        assert!(why.contains("nros-board-mps2-an385-zephyr"), "{why}");

        // `{host_arch}` is this host's, the way zephyr-lang-rust maps native_sim.
        let sim = resolve_board(&catalog, "zephyr").expect("native_sim board");
        let host = format!("{}-unknown-none", std::env::consts::ARCH);
        assert_eq!(rust_target_disagreement(sim, &host), None);

        // No `[board.zephyr] rust_target`: no claim, nothing to refuse.
        let threadx = resolve_board(&catalog, "rv-virt-threadx").expect("rv-virt-threadx");
        assert_eq!(rust_target_disagreement(threadx, "anything"), None);
    }

    /// Issue 2211 — an image naming the `zephyr` family, configured with
    /// `-b mps2/an385`, is checked against mps2/an385's triple, not the
    /// family's native_sim one; with no `-b` the image's board answers.
    #[test]
    fn the_west_board_picks_the_rust_target_board() {
        let root = repo_root();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("in-tree catalog");
        let d = rust_target_board(&catalog, "zephyr", Some("mps2/an385")).expect("resolves");
        assert_eq!(rust_target_disagreement(d, "thumbv7m-none-eabi"), None);
        let d = rust_target_board(&catalog, "zephyr", None).expect("resolves");
        assert!(rust_target_disagreement(d, "thumbv7m-none-eabi").is_some());
        // A `-b` the catalog does not know keeps the image's board.
        let d = rust_target_board(&catalog, "zephyr", Some("no_such/board")).expect("resolves");
        assert!(rust_target_disagreement(d, "thumbv7m-none-eabi").is_some());
    }

    /// phase-484 W2b — a board's own `[env]` facts reach every road through
    /// this verb, and a `system.toml`-less cargo leaf is attributed to the one
    /// board crate it depends on.
    #[test]
    fn an_environment_value_beats_a_non_forced_descriptor_row_only() {
        // phase-517 W10 — cargo's own `[env]` rule, on the cmake road too.
        let root = repo_root();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("in-tree catalog");
        let d = resolve_board(&catalog, "rv-virt-threadx").expect("rv-virt-threadx");
        let cc = "CC_riscv64gc_unknown_none_elf";
        let all = descriptor_env_rows_with(d, &root, |_| false);
        assert!(all.iter().any(|(k, _)| k == cc), "{all:?}");
        let set = descriptor_env_rows_with(d, &root, |_| true);
        assert!(
            !set.iter().any(|(k, _)| k == cc),
            "a lane's CC wins: {set:?}"
        );
        assert!(
            set.iter().any(|(k, _)| k == "THREADX_PORT"),
            "a forced row is delivered whatever the environment says: {set:?}"
        );
    }

    /// Issue 2341 — every in-tree board states, as a descriptor `[env]` row,
    /// each `required_env` fact its platform manifest lists, because that row
    /// is the only carrier of the fact to the cargo half of a CMake build
    /// (`zpico-sys` panics on its absence). `freertos-posix` set its port on
    /// the CMake half only, so its zenoh image never built.
    #[test]
    fn every_board_states_its_platforms_required_env() {
        let root = repo_root();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("in-tree catalog");
        let mut manifests: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for e in std::fs::read_dir(root.join("packages/platform")).unwrap() {
            let p = e.unwrap().path().join(PLATFORM_CONFIG_FILENAME);
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let doc: toml::Table = text.parse().expect("platform manifest parses");
            let strs = |v: Option<&toml::Value>, key: Option<&str>| -> Vec<String> {
                v.and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|row| key.is_none() || row.get("when").is_none())
                    .filter_map(|row| match key {
                        Some(k) => row.get(k)?.as_str(),
                        None => row.as_str(),
                    })
                    .map(str::to_string)
                    .collect()
            };
            manifests.push((
                strs(doc.get("names"), None),
                strs(doc.get("required_env"), Some("name")),
            ));
        }
        let mut missing = Vec::new();
        for d in catalog.descriptors() {
            let Some(src) = d.source.as_deref() else {
                continue;
            };
            if !root.join(src).starts_with(root.join("packages/boards")) {
                continue;
            }
            let kebab = d.platform.kebab();
            let required = manifests
                .iter()
                .filter(|(names, _)| names.iter().any(|n| n == kebab))
                .flat_map(|(_, req)| req.iter());
            let rows = descriptor_env_rows_with(d, &root, |_| false);
            for name in required {
                if !rows.iter().any(|(k, _)| k == name) {
                    missing.push(format!("{} ({kebab}): {name}", d.names[0]));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "boards missing a required_env row in their descriptor `[env]`: {missing:?}"
        );
    }

    #[test]
    fn a_cargo_leaf_gets_its_boards_descriptor_env_rows() {
        let root = repo_root();
        let leaf = tempfile::tempdir().unwrap();
        std::fs::write(
            leaf.path().join("Cargo.toml"),
            "[package]\nname = \"x\"\n[dependencies]\nnros-board-mps2-an385-freertos = \"*\"\n",
        )
        .unwrap();
        let board = board_of_cargo_leaf(leaf.path(), &root)
            .expect("attributed")
            .expect("one board crate");
        let catalog = BoardCatalog::load(&root).unwrap();
        let facts = resolve_one(
            "t",
            &root,
            &catalog,
            "test",
            &board,
            &BTreeMap::new(),
            &|_| None,
        )
        .unwrap();
        assert_eq!(
            facts.get("FREERTOS_PORT").map(String::as_str),
            Some("GCC_ARM_CM3")
        );
        assert!(
            facts
                .get("FREERTOS_CONFIG_DIR")
                .is_some_and(|d| d.ends_with("nros-board-mps2-an385-freertos/config")),
            "{facts:?}"
        );
    }

    /// Issue 2637 -- a board package the WORKSPACE carries is found by
    /// `nros build`'s catalog and by this verb alike, with no
    /// `$NROS_EXTRA_BOARD_PATH`. Asked of the bringup dir, as the west
    /// configure asks (`NanoRosBoardFacts.cmake`), and of the workspace root.
    #[test]
    fn a_workspace_board_package_resolves_here_as_it_does_for_nros_build() {
        let ws = tempfile::tempdir().unwrap();
        let board = ws.path().join("src").join("my_board");
        let bringup = ws.path().join("src").join("my_bringup");
        std::fs::create_dir_all(&board).unwrap();
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            board.join("nros-board.toml"),
            "[[board]]\nnames = [\"my-ws-board\"]\nplatform = \"zephyr\"\n\
             toolchain = \"stable\"\nentry_kind = \"zephyr-staticlib\"\n\
             supported_netstacks = []\n\n[board.zephyr]\nwest_board = \"qemu_cortex_m3\"\n",
        )
        .unwrap();
        let pkg = |name: &str, export: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                 <version>0.0.0</version>\n  <description>t</description>\n  \
                 <maintainer email=\"t@example.com\">t</maintainer>\n  \
                 <license>Apache-2.0</license>\n  <export>\n    \
                 <build_type>nros_cmake</build_type>\n{export}  </export>\n</package>\n"
            )
        };
        std::fs::write(
            board.join("package.xml"),
            pkg(
                "my_board",
                "    <nano_ros_provides kind=\"board\" name=\"my-ws-board\"/>\n",
            ),
        )
        .unwrap();
        std::fs::write(bringup.join("package.xml"), pkg("my_bringup", "")).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.ws]\nboard = \"my-ws-board\"\n",
        )
        .unwrap();

        let root = repo_root();
        // `nros build`'s catalog: the checkout plus the workspace's packages.
        let build = crate::cmd::board::workspace_catalog(&root, ws.path()).unwrap();
        assert!(
            resolve_board(&build, "my-ws-board").is_some(),
            "nros build's catalog"
        );
        // The checkout's catalog alone does not have it: the case this guards.
        let checkout = BoardCatalog::load_with_extra(&root, &[]).unwrap();
        assert!(resolve_board(&checkout, "my-ws-board").is_none());
        for dir in [bringup.as_path(), ws.path()] {
            let here = crate::cmd::board::catalog_for_dir(&root, dir).unwrap();
            assert!(
                resolve_board(&here, "my-ws-board").is_some(),
                "{}",
                dir.display()
            );
        }
        let facts = resolve(&bringup, &root, Some("ws"), None, &|_| None)
            .expect("board-facts resolves the workspace's own board");
        assert_eq!(
            facts.get("NROS_BOARD").map(String::as_str),
            Some("my-ws-board")
        );
    }

    /// Issue 2229 — a named image asked of a dir that cannot state it (a
    /// Zephyr application whose `system.toml` lives at
    /// `NROS_IMAGE_SYSTEM_DIR`) is refused naming the image and where to
    /// look, never as a failed read of a `Cargo.toml` nobody wrote.
    #[test]
    fn a_named_image_in_a_dir_with_no_manifest_names_the_image() {
        let app = tempfile::tempdir().unwrap();
        let err = run(BoardFactsArgs {
            path: app.path().to_path_buf(),
            nano_ros_path: Some(repo_root()),
            deploy: Some("zephyr_native_sim".into()),
            board: None,
            rust_target: None,
            zephyr_board: None,
            host_build: false,
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("--deploy zephyr_native_sim"), "{err}");
        assert!(err.contains("[image.zephyr_native_sim]"), "{err}");
        assert!(!err.contains("reading"), "{err}");
    }

    /// Issue 2224 — the same named image asked of a cargo dir that depends on
    /// no catalogued board crate (a generated Zephyr entry depends on
    /// `nros-board-zephyr`, which no descriptor claims: the board is `-b`) is a
    /// refusal naming the image, never a panic.
    #[test]
    fn a_named_image_in_a_cargo_dir_on_no_board_crate_is_refused_not_a_panic() {
        let app = tempfile::tempdir().unwrap();
        std::fs::write(
            app.path().join("Cargo.toml"),
            "[package]\nname = \"zephyr_entry\"\n[dependencies]\nnros-board-zephyr = \"*\"\n",
        )
        .unwrap();
        let err = run(BoardFactsArgs {
            path: app.path().to_path_buf(),
            nano_ros_path: Some(repo_root()),
            deploy: Some("zephyr".into()),
            board: None,
            rust_target: None,
            zephyr_board: None,
            host_build: false,
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("--deploy zephyr"), "{err}");
        assert!(err.contains("[image.zephyr]"), "{err}");
        assert!(err.contains("no board crate"), "{err}");
    }

    /// GitHub #5419 — a board-only bringup (images on two different cross
    /// boards, which `resolve` refuses as ambiguous) asked for a HOST build
    /// gets the host board's facts, not either image's; a cross board, or a
    /// named image, is refused.
    #[test]
    fn a_host_build_of_a_board_only_bringup_answers_for_the_host_board() {
        let root = repo_root();
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/island_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"island\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n\n[image.qemu]\nboard = \"mps2-an385-freertos\"\n",
        )
        .unwrap();
        let env = |_: &str| None;
        let ambiguous = resolve(ws.path(), &root, None, None, &env)
            .unwrap_err()
            .to_string();
        assert!(ambiguous.contains("resolve DIFFERENTLY"), "{ambiguous}");

        let facts = resolve_host_build(ws.path(), &root, None, &env).unwrap();
        assert_eq!(
            facts.get("NROS_PLATFORM_NAME").map(String::as_str),
            Some("posix"),
            "{facts:?}"
        );
        assert!(
            !facts.contains_key("FREERTOS_PORT"),
            "a cross board's facts leaked: {facts:?}"
        );

        let cross = resolve_host_build(ws.path(), &root, Some("mps2-an385-freertos"), &env)
            .unwrap_err()
            .to_string();
        assert!(cross.contains("not a host board"), "{cross}");

        let named = run(BoardFactsArgs {
            path: ws.path().to_path_buf(),
            nano_ros_path: Some(root.clone()),
            deploy: Some("zephyr".into()),
            board: None,
            rust_target: None,
            zephyr_board: None,
            host_build: true,
        })
        .unwrap_err()
        .to_string();
        assert!(named.contains("--deploy zephyr names an image"), "{named}");
    }

    /// Issue 0941 — the configures with no board facts to carry are an
    /// ANSWER (`Some(reason)`), never a guess and never an error; anything that
    /// names a board or an image is not among them.
    #[test]
    fn only_a_configure_that_names_no_board_has_nothing_to_carry() {
        let root = repo_root();
        let args = |board: Option<&str>| BoardFactsArgs {
            path: PathBuf::new(),
            nano_ros_path: None,
            deploy: None,
            board: board.map(str::to_string),
            rust_target: None,
            zephyr_board: None,
            host_build: false,
        };
        // A guest project: no system.toml, no Cargo.toml.
        let guest = tempfile::tempdir().unwrap();
        let why = nothing_to_carry(guest.path(), &root, false, &args(None)).unwrap();
        assert!(why.is_some_and(|w| w.contains("nothing names a board")));
        // A cargo dir on no board crate (a host tool): nothing, not an error.
        let host = tempfile::tempdir().unwrap();
        std::fs::write(host.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        assert_eq!(board_of_cargo_leaf(host.path(), &root).unwrap(), None);
        assert!(
            nothing_to_carry(host.path(), &root, false, &args(None))
                .unwrap()
                .is_some()
        );
        // A bringup that declares no image builds nothing for a board.
        let bringup = tempfile::tempdir().unwrap();
        std::fs::write(
            bringup.path().join("system.toml"),
            "[system]\nname = \"b\"\nrmw = \"zenoh\"\ndomain_id = 0\n",
        )
        .unwrap();
        assert!(
            nothing_to_carry(bringup.path(), &root, true, &args(None))
                .unwrap()
                .is_some_and(|w| w.contains("[image.*]"))
        );
        // Naming a board is never "nothing": it must resolve or fail.
        assert_eq!(
            nothing_to_carry(guest.path(), &root, false, &args(Some("linux"))).unwrap(),
            None
        );
        // An image that exists must resolve, too.
        std::fs::write(
            bringup.path().join("system.toml"),
            "[system]\nname = \"b\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.x]\nboard = \"no-such-board\"\n",
        )
        .unwrap();
        assert_eq!(
            nothing_to_carry(bringup.path(), &root, true, &args(None)).unwrap(),
            None
        );
    }

    fn ws_with(system: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("system.toml"), system).unwrap();
        d
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            // packages/cli/nros-cli-core -> cli -> packages -> repo root
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    const FREERTOS_WS: &str = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[image.freertos]
board = "mps2-an385-freertos"

[board_config."mps2-an385-freertos"]
netstack = "lwip"
sdk = { freertos = "{env:FREERTOS_DIR}", lwip = "{env:LWIP_DIR}" }
"#;

    /// phase-400 W1 — a platform package in the USER's workspace is found
    /// WITHOUT anyone exporting `NROS_PLATFORMS_DIR`.
    ///
    /// The assertion is on the emitted search path rather than on a built
    /// artifact because this seam's job ends at handing the path down; that the
    /// resolver then honours it is `platform_config`'s own coverage.
    #[test]
    fn workspace_platform_package_joins_the_search_path() {
        let ws = ws_with(FREERTOS_WS);
        let pkg = ws.path().join("src/nros-platform-acme");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join(PLATFORM_CONFIG_FILENAME), "names = [\"acme\"]\n").unwrap();

        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            _ => None,
        };
        let facts = resolve(ws.path(), &repo_root(), None, None, &env).expect("resolves");
        let path = facts
            .get("NROS_PLATFORMS_DIR")
            .expect("workspace platform packages put a root on the search path");
        let want = ws.path().join("src").display().to_string();
        assert!(
            path.split(':').any(|p| p == want),
            "search path {path} is missing the workspace root {want}"
        );
    }

    /// A caller's own value stays AHEAD of what discovery found — the override
    /// is still an override.
    #[test]
    fn explicit_platforms_dir_outranks_discovery() {
        let ws = ws_with(FREERTOS_WS);
        let pkg = ws.path().join("src/nros-platform-acme");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join(PLATFORM_CONFIG_FILENAME), "names = [\"acme\"]\n").unwrap();

        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            "NROS_PLATFORMS_DIR" => Some("/opt/mine".to_string()),
            _ => None,
        };
        let facts = resolve(ws.path(), &repo_root(), None, None, &env).expect("resolves");
        let path = facts.get("NROS_PLATFORMS_DIR").expect("set");
        assert!(
            path.starts_with("/opt/mine:"),
            "explicit root must come first, got {path}"
        );
    }

    /// A workspace with no platform package of its own emits nothing — the
    /// in-tree default search path is not something this seam should restate.
    #[test]
    fn plain_workspace_adds_no_search_path() {
        let ws = ws_with(FREERTOS_WS);
        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            _ => None,
        };
        let facts = resolve(ws.path(), &repo_root(), None, None, &env).expect("resolves");
        assert_eq!(facts.get("NROS_PLATFORMS_DIR"), None);
    }

    /// #6044 -- a workspace board package whose `cargo_config` `[env]` row
    /// names `${env:TI_ROOT}`.
    fn ws_with_env_board() -> (tempfile::TempDir, PathBuf) {
        // A workspace is recognised by `src/<pkg>/system.toml`, and its own
        // board packages sit beside the bringup.
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.r5f]\nboard = \"outside-env\"\n",
        )
        .unwrap();
        let dir = ws.path().join("src/nros-board-outside-env");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nros-board.toml"),
            r#"[[board]]
names = ["outside-env"]
platform = "freertos"
toolchain = "stable"
entry_kind = "board-run"
supported_netstacks = []
cargo_config = '''
[env]
FREERTOS_DIR = "${env:TI_ROOT}/freertos"
'''
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_outside_env</name><export><nano_ros_provides kind="board" name="outside-env"/></export></package>"#,
        )
        .unwrap();
        (ws, bringup)
    }

    /// #6044 -- the cmake road carries the board's `[env]` rows too (board
    /// facts), so `${env:NAME}` is expanded there as on the cargo road, with
    /// no TOML escaping of a value already read out of the TOML.
    #[test]
    fn a_board_env_token_reaches_the_cmake_road_expanded() {
        let (_ws, bringup) = ws_with_env_board();
        let env = |k: &str| (k == "TI_ROOT").then(|| r"/opt/ti\sdk".to_string());
        let facts = resolve(&bringup, &repo_root(), None, None, &env).expect("resolves");
        assert_eq!(
            facts.get("FREERTOS_DIR").map(String::as_str),
            Some(r"/opt/ti\sdk/freertos")
        );
    }

    /// #6044 -- and an unset variable is refused there by name.
    #[test]
    fn an_unset_board_env_token_is_refused_on_the_cmake_road() {
        let (_ws, bringup) = ws_with_env_board();
        let err =
            resolve(&bringup, &repo_root(), None, None, &|_| None).expect_err("TI_ROOT is unset");
        assert!(
            format!("{err:#}").contains("`TI_ROOT` is not set"),
            "{err:#}"
        );
    }

    /// #6044 / #6046 -- a workspace board package stating `[board.c]` and a
    /// `${env:NAME}` `[env]` row, with a site block adding to `[board.c]`.
    fn ws_with_c_board(site: &str) -> (tempfile::TempDir, PathBuf) {
        // A workspace is recognised by `src/<pkg>/system.toml`, and its own
        // board packages sit beside the bringup.
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            format!(
                "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                 [image.r5f]\nboard = \"outside-c\"\n\n{site}"
            ),
        )
        .unwrap();
        let dir = ws.path().join("src/nros-board-outside-c");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nros-board.toml"),
            r#"[[board]]
names = ["outside-c"]
platform = "freertos"
toolchain = "stable"
entry_kind = "board-run"
supported_netstacks = []
cargo_config = '''
[env]
FREERTOS_DIR = "${env:TI_ROOT}/freertos"
'''
[board.c]
include_dirs = ["${board_dir}/inc", "${env:TI_ROOT}/pdk"]
defines = ["BUILD_MCU2_0"]
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_outside_c</name><export><nano_ros_provides kind="board" name="outside-c"/></export></package>"#,
        )
        .unwrap();
        (ws, bringup)
    }

    /// #6046 -- the board's `[board.c]` first, then the site block's, joined
    /// with the unit separator; a define holding `:` and `;` survives. #6044
    /// -- the board's `${env:NAME}` row reaches the cmake road expanded.
    #[test]
    fn board_c_and_site_c_are_one_list_board_first() {
        let (_ws, bringup) = ws_with_c_board(
            "[board_config.\"outside-c\"]\ninclude_dirs = [\"{env:SDK}/b\"]\n\
             defines = [\"VER=1:2;3\"]\n",
        );
        let env = |k: &str| match k {
            "TI_ROOT" => Some("/opt/ti".to_string()),
            "SDK" => Some("/opt/sdk".to_string()),
            _ => None,
        };
        let facts = resolve(&bringup, &repo_root(), None, None, &env).expect("resolves");
        let us = BOARD_C_LIST_SEP.to_string();
        let board_dir = std::fs::canonicalize(bringup.join("../nros-board-outside-c")).unwrap();
        let dirs = [
            format!("{}/inc", board_dir.display()),
            "/opt/ti/pdk".to_string(),
            "/opt/sdk/b".to_string(),
        ]
        .join(&us);
        assert_eq!(facts.get(BOARD_C_INCLUDE_DIRS), Some(&dirs));
        let defines = ["BUILD_MCU2_0", "VER=1:2;3"].join(&us);
        assert_eq!(facts.get(BOARD_C_DEFINES), Some(&defines));
        assert_eq!(
            facts.get("FREERTOS_DIR").map(String::as_str),
            Some("/opt/ti/freertos")
        );
    }

    /// #6044 / #6046 -- an unset variable the board names is refused by name,
    /// never delivered as an empty path.
    #[test]
    fn an_unset_board_variable_is_refused_by_name() {
        let (_ws, bringup) = ws_with_c_board("");
        let err =
            resolve(&bringup, &repo_root(), None, None, &|_| None).expect_err("TI_ROOT is unset");
        assert!(
            format!("{err:#}").contains("`TI_ROOT` is not set"),
            "{err:#}"
        );
    }

    /// The whole point of the wave: one call, both halves, in the shape a
    /// cargo invoker can export.
    #[test]
    fn resolves_board_rung_and_site_config_together() {
        let ws = ws_with(FREERTOS_WS);
        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            _ => None,
        };
        let facts = resolve(ws.path(), &repo_root(), None, None, &env).expect("resolves");

        assert_eq!(
            facts.get("NROS_BOARD").map(String::as_str),
            Some("mps2-an385-freertos")
        );
        assert_eq!(
            facts.get("NROS_NETSTACK"),
            None,
            "issue 1063 — the netstack is VALIDATED, never emitted: nothing read \
             it, and a per-board cmake file already knows its own stack"
        );
        assert_eq!(
            facts.get("NROS_SDK_FREERTOS").map(String::as_str),
            Some("/opt/freertos")
        );
        assert_eq!(
            facts.get("NROS_SDK_LWIP").map(String::as_str),
            Some("/opt/lwip")
        );
        // The board rung's own carrier — an ABSOLUTE path, because the consumer
        // is a build script whose CWD is its own crate, not the leaf.
        let toml_path = facts.get("NROS_BOARD_TOML").expect("board rung delivered");
        assert!(toml_path.ends_with("nros-board.toml"), "{toml_path}");
        assert!(Path::new(toml_path).is_absolute(), "{toml_path}");
        assert!(Path::new(toml_path).is_file(), "{toml_path} does not exist");
    }

    /// W4's domain is enforced at THIS seam — the one place that holds the
    /// board descriptor and the deploy's request at the same time.
    #[test]
    /// Issue 1063 made this test load-bearing in a way it was not before.
    ///
    /// The `NROS_NETSTACK` emission is gone, so `resolve_netstack`'s Ok value is
    /// now unused — which means a future edit could delete the CALL and every
    /// other test in this module would still pass. This one would not. It is
    /// what keeps the validation alive.
    ///
    /// The message wording is also a contract, not a nicety:
    /// `NanoRosBoardFacts.cmake` matches on "does not support netstack" /
    /// "supported_netstacks" to turn this into a configure FATAL_ERROR.
    fn an_unsupported_netstack_fails_the_resolution() {
        let ws = ws_with(&FREERTOS_WS.replace("\"lwip\"", "\"netxduo\""));
        let err = resolve(ws.path(), &repo_root(), None, None, &|_| None)
            .expect_err("netxduo is not in the freertos board's domain");
        let msg = format!("{err:#}");
        assert!(msg.contains("netxduo") && msg.contains("lwip"), "{msg}");
    }

    /// An unset `{env:VAR}` is an error, not an empty string: a silently blank
    /// SDK root becomes a compile failure inside a vendor tree.
    #[test]
    fn an_unset_env_reference_is_refused() {
        let ws = ws_with(FREERTOS_WS);
        let err = resolve(ws.path(), &repo_root(), None, None, &|_| None).expect_err("no env set");
        assert!(format!("{err:#}").contains("FREERTOS_DIR"), "{err:#}");
    }

    /// Two deploy blocks on the same board are ONE answer — `examples/workspaces/mixed`
    /// ships exactly that pair, and refusing it would block every cmake build of
    /// that workspace over a distinction with no consequence.
    ///
    /// Under a board-keyed site table they cannot even differ: both reach the
    /// same `[board_config.*]` block. This used to need a per-block site table
    /// on each deploy, which is the duplication issue 0951 removed.
    #[test]
    fn duplicate_deploys_that_agree_are_not_ambiguous() {
        let ws = ws_with(&format!(
            "{FREERTOS_WS}\n[image.mps2-an385-freertos]\nboard = \"mps2-an385-freertos\"\n\
             rmw = \"zenoh\"\n"
        ));
        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            _ => None,
        };
        let facts = resolve(
            ws.path(),
            &repo_root(),
            None,
            Some("mps2-an385-freertos"),
            &env,
        )
        .expect("agreeing duplicates resolve");
        assert_eq!(
            facts.get("NROS_NETSTACK"),
            None,
            "issue 1063 — the netstack is VALIDATED, never emitted: nothing read \
             it, and a per-board cmake file already knows its own stack"
        );
    }

    /// …and DISAGREEING duplicates are no longer REFUSED — they are
    /// UNREPRESENTABLE.
    ///
    /// Two deploy blocks naming one board used to carry a site table each, so
    /// they could state different SDK roots for the same hardware; `resolve`
    /// compared the resolutions and refused a conflict. Keying the table by
    /// board deletes the shape instead of detecting it, which is why the
    /// agree/disagree comparison in `resolve` now has nothing to catch. This
    /// test is what says that is deliberate rather than a lost check.
    #[test]
    fn two_deploys_on_one_board_cannot_disagree() {
        let ws = ws_with(&format!(
            "{FREERTOS_WS}\n[image.other]\nboard = \"mps2-an385-freertos\"\nrmw = \"zenoh\"\n"
        ));
        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            _ => None,
        };
        let by_board = resolve(
            ws.path(),
            &repo_root(),
            None,
            Some("mps2-an385-freertos"),
            &env,
        )
        .expect("one board, one answer");
        let by_name =
            resolve(ws.path(), &repo_root(), Some("other"), None, &env).expect("named deploy");
        assert_eq!(by_board, by_name, "the board decides, not the deploy key");
        assert_eq!(
            by_board.get("NROS_SDK_FREERTOS").map(String::as_str),
            Some("/opt/freertos")
        );
    }

    /// issue 0755 — `--deploy` still selects, but among DIFFERENT BOARDS.
    ///
    /// That is what threading it from the cmake wrapper buys: one bringup with
    /// deploys for posix + fvp + hardware turns board facts into a silent skip
    /// without it. What it no longer arbitrates is two spellings of ONE board —
    /// see `two_deploys_on_one_board_cannot_disagree`.
    #[test]
    fn naming_the_deploy_picks_among_boards() {
        let ws = ws_with(&format!(
            "{FREERTOS_WS}\n[image.nuttx]\nboard = \"qemu-armv7a-nuttx\"\nrmw = \"zenoh\"\n\n\
             [board_config.\"qemu-armv7a-nuttx\"]\n\
             sdk = {{ nuttx = \"{{env:NUTTX_DIR}}\" }}\n"
        ));
        let env = |k: &str| match k {
            "FREERTOS_DIR" => Some("/opt/freertos".to_string()),
            "LWIP_DIR" => Some("/opt/lwip".to_string()),
            "NUTTX_DIR" => Some("/opt/nuttx".to_string()),
            _ => None,
        };
        let nuttx = resolve(ws.path(), &repo_root(), Some("nuttx"), None, &env)
            .expect("the named deploy resolves");
        assert_eq!(
            nuttx.get("NROS_SDK_NUTTX").map(String::as_str),
            Some("/opt/nuttx")
        );
        assert!(
            !nuttx.contains_key("NROS_SDK_FREERTOS"),
            "the other board's site block must not leak in: {nuttx:?}"
        );
    }

    /// A workspace with several bringups (`examples/workspaces/realtime-c`
    /// has two) is resolved by the deploy or board the configure names; with
    /// neither, or with a name no bringup has, it is still refused.
    #[test]
    fn the_named_deploy_picks_the_bringup() {
        let ws = tempfile::tempdir().unwrap();
        for (dir, body) in [
            (
                "demo_bringup",
                "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n[image.freertos]\nboard = \"mps2-an385-freertos\"\n",
            ),
            (
                "smp_bringup",
                "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n[image.zephyr_smp]\nboard = \"qemu-cortex-a53\"\n",
            ),
        ] {
            let d = ws.path().join("src").join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("system.toml"), body).unwrap();
        }
        let root = repo_root();
        let facts = resolve(ws.path(), &root, Some("freertos"), None, &|_| None)
            .expect("the named image picks demo_bringup");
        assert_eq!(
            facts.get("FREERTOS_PORT").map(String::as_str),
            Some("GCC_ARM_CM3")
        );
        let by_board = resolve(ws.path(), &root, None, Some("qemu-cortex-a53"), &|_| None)
            .expect("the named board picks smp_bringup");
        assert_eq!(
            by_board.get("NROS_BOARD").map(String::as_str),
            Some("qemu-cortex-a53")
        );
        let none = resolve(ws.path(), &root, None, None, &|_| None).unwrap_err();
        assert!(none.to_string().contains("2 bringups"), "{none}");
        let miss = resolve(ws.path(), &root, Some("nope"), None, &|_| None).unwrap_err();
        assert!(miss.to_string().contains("none of 2 bringups"), "{miss}");
    }

    /// Issue 2199 — a single-package leaf builds the image its own rule picks
    /// (`[system] default_images`), so a configure that names none resolves
    /// THAT image's board — the one `nros ws leaf-system` hands the Zephyr hook
    /// — rather than every image the file declares.
    #[test]
    fn a_leaf_resolves_its_default_image_when_none_is_named() {
        let ws = ws_with(
            "[system]\nname = \"l\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             default_images = [\"smp\"]\n\
             [image.a_freertos]\nboard = \"mps2-an385-freertos\"\n\
             [image.smp]\nboard = \"qemu-cortex-a53\"\n",
        );
        std::fs::write(ws.path().join("CMakeLists.txt"), "").unwrap();
        let facts = resolve(ws.path(), &repo_root(), None, None, &|_| None)
            .expect("the leaf's default image resolves");
        assert_eq!(
            facts.get("NROS_BOARD").map(String::as_str),
            Some("qemu-cortex-a53")
        );
        // A named deploy still chooses for itself, default or not.
        let named = resolve(ws.path(), &repo_root(), Some("a_freertos"), None, &|_| None)
            .expect("the named image resolves");
        assert_eq!(
            named.get("NROS_BOARD").map(String::as_str),
            Some("mps2-an385-freertos")
        );
    }

    /// Issue 2199 — the board refusal names the image that is being built, and
    /// when nothing chose one it names every image on that board, never the
    /// first in key order alone.
    #[test]
    fn an_unknown_board_refusal_names_the_right_images() {
        let body = "[system]\nname = \"l\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                    default_images = [\"xiao_serial\"]\n\
                    [image.xiao_serial]\nboard = \"no-such-board\"\n\
                    [image.xiao_cdc]\nboard = \"no-such-board\"\n";
        let leaf = ws_with(body);
        std::fs::write(leaf.path().join("CMakeLists.txt"), "").unwrap();
        let e = resolve(leaf.path(), &repo_root(), None, None, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("(deploy `xiao_serial`)"), "{e}");
        assert!(!e.contains("xiao_cdc"), "{e}");

        // No manifest: a bringup builds every image, so both are named.
        let bringup = ws_with(body);
        let e = resolve(bringup.path(), &repo_root(), None, None, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("(deploys `xiao_cdc`, `xiao_serial`)"), "{e}");
    }

    /// The regression this file's own gate demanded and this resolver could
    /// not serve: `examples/workspaces/realtime-rust` has SEVEN images and ZERO
    /// deploy blocks, so selecting candidates from `[deploy.*]` alone (retired since) made its
    /// site table — which `check-site-config` requires — unreachable.
    #[test]
    fn an_image_only_workspace_resolves() {
        let ws = ws_with(
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[image.fw]
board = "mps2-an385-freertos"

[board_config."mps2-an385-freertos"]
netstack = "lwip"
sdk = { freertos = "/opt/freertos", lwip = "/opt/lwip" }
"#,
        );
        let facts = resolve(ws.path(), &repo_root(), None, None, &|_| None)
            .expect("an image names the board");
        assert_eq!(
            facts.get("NROS_BOARD").map(String::as_str),
            Some("mps2-an385-freertos")
        );
        assert_eq!(
            facts.get("NROS_NETSTACK"),
            None,
            "issue 1063 — the netstack is VALIDATED, never emitted: nothing read \
             it, and a per-board cmake file already knows its own stack"
        );
        // And both selectors reach it.
        assert!(resolve(ws.path(), &repo_root(), Some("fw"), None, &|_| None).is_ok());
        assert!(
            resolve(
                ws.path(),
                &repo_root(),
                None,
                Some("mps2-an385-freertos"),
                &|_| None
            )
            .is_ok()
        );
    }

    /// Two boards share `packages/boards/nros-board-nuttx/nros-board.toml`, so
    /// a descriptor compared by its FILE answers "same board" for an arm and a
    /// riscv target. `--board rv-virt-nuttx` would then hand the build the
    /// arm board's facts — a wrong answer that reports success.
    #[test]
    fn two_boards_in_one_descriptor_file_stay_distinct() {
        let ws = ws_with(
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[image.arm]
board = "qemu-armv7a-nuttx"

[image.riscv]
board = "nuttx-riscv"

[board_config."qemu-armv7a-nuttx"]
sdk = { nuttx = "/opt/arm", nuttx_apps = "/opt/arm-apps" }

[board_config."rv-virt-nuttx"]
sdk = { nuttx = "/opt/riscv", nuttx_apps = "/opt/riscv-apps" }
"#,
        );
        let arm = resolve(
            ws.path(),
            &repo_root(),
            None,
            Some("qemu-armv7a-nuttx"),
            &|_| None,
        )
        .expect("arm resolves");
        assert_eq!(
            arm.get("NROS_SDK_NUTTX").map(String::as_str),
            Some("/opt/arm")
        );
        // `nuttx-riscv` is the descriptor's declared name; `rv-virt-nuttx`
        // is another spelling of the SAME entry, so both must find the riscv
        // block and neither may find the arm one.
        for spelling in ["nuttx-riscv", "rv-virt-nuttx"] {
            let r = resolve(ws.path(), &repo_root(), None, Some(spelling), &|_| None)
                .unwrap_or_else(|e| panic!("{spelling} resolves: {e}"));
            assert_eq!(
                r.get("NROS_SDK_NUTTX").map(String::as_str),
                Some("/opt/riscv"),
                "{spelling} must not resolve the arm board"
            );
        }
    }

    /// The site key is matched by RESOLUTION, not by text — a board has several
    /// legal spellings and every one of them must find the same block. Keying
    /// on the string is issue 0606 one table over: a block authored under the
    /// descriptor's declared name would be invisible to a build spelling the
    /// board by its directory.
    #[test]
    fn a_site_block_under_an_alias_spelling_still_resolves() {
        let ws = ws_with(
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[image.freertos]
board = "mps2-an385-freertos"

[board_config.freertos]
netstack = "lwip"
sdk = { freertos = "/opt/freertos" }
"#,
        );
        let facts = resolve(ws.path(), &repo_root(), None, None, &|_| None)
            .expect("the `freertos` key names the same board as the directory spelling");
        assert_eq!(
            facts.get("NROS_NETSTACK"),
            None,
            "issue 1063 — the netstack is VALIDATED, never emitted: nothing read \
             it, and a per-board cmake file already knows its own stack"
        );
        assert_eq!(
            facts.get("NROS_SDK_FREERTOS").map(String::as_str),
            Some("/opt/freertos")
        );
    }

    /// `board = "mps2-an385-freertos"` is the DIRECTORY spelling, which that
    /// descriptor does not carry in `names`. Every in-tree site block uses it.
    #[test]
    fn a_board_named_by_its_directory_still_resolves() {
        let catalog = BoardCatalog::load(&repo_root()).expect("in-tree catalog");
        assert!(resolve_board(&catalog, "mps2-an385-freertos").is_some());
        assert!(
            resolve_board(&catalog, "freertos").is_some(),
            "declared name"
        );
        assert!(resolve_board(&catalog, "no-such-board").is_none());
    }

    /// A `[board_config]` block keyed by another spelling of the image's
    /// board still states its connect budget, and a leaf image's own knob
    /// wins over it.
    #[test]
    fn a_leaf_image_reads_its_board_config_budget_through_the_catalog() {
        use nros_orchestration_ir::leaf_system::{self, KnobValue};
        let root = repo_root();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("in-tree catalog");
        let leaf = tempfile::tempdir().unwrap();
        std::fs::write(
            leaf.path().join("Cargo.toml"),
            "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let body = "[system]\nname = \"leaf\"\n\n\
                    [image.qemu]\nboard = \"mps2-an385-freertos\"\n\
                    locator = \"tcp/10.0.2.2:7447\"\n\n\
                    [board_config.freertos]\nconnect_timeout_ms = 10000\n";
        std::fs::write(leaf.path().join("system.toml"), body).unwrap();
        let mut l = leaf_system::read(leaf.path()).unwrap().expect("a leaf");
        fold_leaf_site_knobs(&mut l, Some(&catalog)).unwrap();
        assert_eq!(
            l.knobs.get("zenoh.connect_timeout_ms"),
            Some(&KnobValue::Int(10000))
        );

        let own = format!("{body}\n[image.qemu.knobs.zenoh]\nconnect_timeout_ms = 3000\n");
        std::fs::write(leaf.path().join("system.toml"), own).unwrap();
        let mut l = leaf_system::read(leaf.path()).unwrap().expect("a leaf");
        fold_leaf_site_knobs(&mut l, Some(&catalog)).unwrap();
        assert_eq!(
            l.knobs.get("zenoh.connect_timeout_ms"),
            Some(&KnobValue::Int(3000))
        );
    }
}
