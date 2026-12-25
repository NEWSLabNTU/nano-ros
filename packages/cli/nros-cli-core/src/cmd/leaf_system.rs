//! `nros ws leaf-system <dir>` — phase-445 W3 (RFC-0098 D3/D5).
//!
//! Prints a single-package leaf's deployment — board, RMW, domain, network
//! identity — as `KEY=VALUE` lines, for a build system that cannot link the
//! reader itself. The C/C++ lanes are that consumer: `find_package(nano_ros)`
//! runs this before it imports nano-ros, so the leaf's `system.toml` chooses
//! the platform module exactly as the retiring `package.xml`
//! `<nano_ros deploy= board= rmw=/>` tuple does.
//!
//! The answer is `nros_orchestration_ir::leaf_system::read`'s — the SAME reader
//! the `nros::main!` proc-macro and `nros sync` use — so a Rust and a C leaf
//! cannot read one `system.toml` two ways. The only thing added here is the
//! DEPLOY token (the C/C++ platform-module axis), derived from the board
//! through the board catalog rather than authored.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use eyre::{Result, eyre};
use nros_orchestration_ir::leaf_system::{self, LeafSystem};

use crate::orchestration::board_descriptor::{BoardCatalog, DeployResolution};

#[derive(Debug, ClapArgs)]
pub struct LeafSystemArgs {
    /// The leaf package directory (holding `system.toml` beside its
    /// `Cargo.toml` / `CMakeLists.txt`).
    pub path: PathBuf,

    /// nano-ros checkout whose board catalog maps the board to its platform.
    /// Default: the checkout enclosing the leaf, then this `nros` binary's own
    /// SDK root.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// Answer for this board instead of the image's.
    ///
    /// The host census of a standalone leaf builds the leaf's own `src/` for
    /// the host (`nros ws entity-census take --leaf`, which configures with
    /// `-DNROS_LEAF_BOARD=linux`). Every other row -- RMW, domain,
    /// locator -- stays the leaf's: only the board, and the deploy token it
    /// implies, change.
    // Issue 1556 item 4.
    #[arg(long, value_name = "BOARD")]
    pub board: Option<String>,

    /// The Zephyr board this build was actually given.
    ///
    /// That is `west build -b`, the module hook's `BOARD`. The image's board
    /// package contributes its snippets and conf files (`NROS_LEAF_SNIPPET`,
    /// `NROS_LEAF_BOARD_CONF`) only when it describes this board
    /// (`BoardDescriptor::builds_west_board`); otherwise both are empty and
    /// `NROS_LEAF_BOARD_NOT_APPLIED=<its west board>` says why. Omitted, the
    /// package is assumed to describe the build.
    // Issue 2179. Omitted keeps the behaviour from before the flag existed.
    #[arg(long, value_name = "WEST_BOARD")]
    pub west_board: Option<String>,

    /// Write the image's own env layers to PATH as a cargo config.
    ///
    /// The layers are what its `transport` implies, then its
    /// `[image.<id>] env` (the APP rung), written as one `[env]` table; the
    /// path is printed as `NROS_LEAF_IMAGE_ENV`.
    ///
    /// The CMAKE road's carrier: every cargo command cmake spawns for the image
    /// passes it as `--config`, so each row lands BELOW an exported variable
    /// exactly as the cargo road's `nros-cargo.toml` does (no `force`). Written
    /// only when the content changes; REMOVED, and the row printed empty, when
    /// the image states nothing, so such a build's cargo command is unchanged.
    // Issue 1712. The APP rung is RFC-0049's.
    #[arg(long, value_name = "PATH")]
    pub image_env_out: Option<PathBuf>,

    /// Answer for this image of the `system.toml` in PATH.
    ///
    /// A leaf with several images (one per RMW) is built once per image, and
    /// the Zephyr module hook passes `-DNROS_IMAGE=<id>` here. With it, PATH
    /// may also be a workspace BRINGUP (a `system.toml` with no build file
    /// beside it), which is how a generated workspace application names its
    /// image. Without it, the leaf's own rule applies: one image, or
    /// `[system] default_images`.
    // phase-481 W1.
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,

    /// Write this image's selection package and `nros-cargo.toml` first.
    ///
    /// Writes the generated selection package and its
    /// `build/<id>/nros-cargo.toml` (what `nros build` writes at stage 4, by the
    /// same writer, `leaf_settings::write`) before printing
    /// `NROS_LEAF_SETTINGS`. A cargo leaf with several images shares ONE
    /// selection directory between them, so a fixture build of one image
    /// writes it here, under the leaf's lock, immediately before its cargo
    /// command. Message codegen is NOT redone: that is `nros sync --image`.
    // Issue 1305.
    #[arg(long)]
    pub write_settings: bool,

    /// With `--write-settings`, the shared cargo target dir the caller will
    /// build this image into.
    ///
    /// The image gets its sizing CLASS in it (the same
    /// `shared_target::apply` `nros build` runs for a caller `--target-dir`):
    /// the settings name the class copy of the descriptor, and the class's
    /// cargo `build.build-dir` is printed as `NROS_LEAF_BUILD_DIR`, for the
    /// caller to hand cargo as `--config build.build-dir=<it>`. Without it the
    /// leaves of one group alternate one build dir's `NROS_SIZING_DESCRIPTOR`
    /// and recompile the core crates on every row, whatever changed.
    // phase-489 W6 (issue 1885's road, for the fixture lanes).
    #[arg(long, value_name = "DIR", requires = "write_settings")]
    pub target_dir: Option<PathBuf>,

    /// Write the image as a Zephyr Kconfig fragment to PATH.
    ///
    /// The fragment holds the RMW choice, the package's language API, the
    /// deploy endpoint from `locator`, and every `[image.<id>] env` row whose
    /// Kconfig symbol (through `nros_zephyr_build::kconfig_key_for`) exists in
    /// the module's `zephyr/Kconfig`. Printed as `NROS_LEAF_KCONFIG`.
    ///
    /// With it, `--image-env-out` carries only the rows NO Kconfig symbol
    /// holds, each also printed as `NROS_LEAF_IMAGE_ENV_ROW=<KEY>=<VALUE>` for
    /// the Zephyr cmake lane's own knob ladder. Written only when the content
    /// changes; removed (and printed empty) when the image states nothing.
    // phase-481 W1 (RFC-0098 D11).
    #[arg(long, value_name = "PATH")]
    pub kconfig_out: Option<PathBuf>,

    /// With `--kconfig-out`, write the image's knob values as Kconfig defaults.
    ///
    /// The knob values are the `[image.<id>] env` rows whose Kconfig symbol is
    /// a registry knob (`nros_zephyr_build::KCONFIG_KNOBS`), written as
    /// prompt-less Kconfig `default`s to PATH,
    /// `<build>/nros/Kconfig.from-system-toml`, which the module's knob
    /// section sources first. Those rows leave the
    /// fragment. Printed as `NROS_LEAF_KCONFIG_DEFAULTS`.
    // phase-484 W5b (RFC-0103 D2a/D2b).
    #[arg(long, value_name = "PATH", requires = "kconfig_out")]
    pub kconfig_defaults_out: Option<PathBuf>,

    /// With `--kconfig-out`, write the knobs of the out-of-tree packages the
    /// image links, prompt-less with the image's values as defaults, to PATH,
    /// `<build>/nros/Kconfig.packages`, which the module's `Kconfig`
    /// `osource`s. Printed as `NROS_LEAF_KCONFIG_PACKAGES`.
    // phase-581 W3 (RFC-0140 D5).
    #[arg(long, value_name = "PATH", requires = "kconfig_out")]
    pub kconfig_packages_out: Option<PathBuf>,

    /// A transient knob value for this build only, `ID=VALUE`.
    ///
    /// `ID` is the registry id: `EXECUTOR_ARENA_BYTES=32`. The Zephyr module hook
    /// passes one per `-DNROS_OVERRIDE_<ID>=<VALUE>` on the configure line;
    /// it replaces the image's own value in `--kconfig-defaults-out`, marked as
    /// an override. Repeatable.
    // phase-484 W5b.
    #[arg(
        long = "override",
        value_name = "ID=VALUE",
        requires = "kconfig_defaults_out"
    )]
    pub overrides: Vec<String>,

    /// The language of the image's ENTRY, for the fragment's API row (`rust`,
    /// `c`, `cpp`), for a caller that knows it better than PATH does -- a
    /// generated workspace application, whose bringup holds no build file.
    /// Default: `Cargo.toml` in PATH is Rust; a `CMakeLists.txt` is the TYPED
    /// Zephyr carrier, C++.
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,

    /// The directory of the package the image's ENTRY is, when it is not
    /// PATH: a Zephyr application in the sibling form, which builds its own
    /// directory and names PATH's `system.toml` as its image. Without
    /// `--language`, the API row is this package's language, not PATH's.
    // #6563 -- PATH held a `Cargo.toml` (the self-pkg's component), so a C
    // entry beside it was rendered the Rust API.
    #[arg(long, value_name = "DIR")]
    pub entry_dir: Option<PathBuf>,

    /// Print only which images the bringup at PATH declares and which of
    /// them build for a host board, as `NROS_LEAF_IMAGES=<id;...>` and
    /// `NROS_LEAF_HOST_IMAGES=<id;...>`, then stop.
    ///
    /// A host image is one whose board descriptor's platform is POSIX, the
    /// question a native workspace configure asks of a bringup it builds
    /// without naming an image. Answers for every image, so it needs no
    /// `--image`, and a bringup that declares none prints both rows empty.
    #[arg(long, conflicts_with_all = ["image", "board", "kconfig_out", "write_settings"])]
    pub host_images: bool,
}

/// The cargo config the cmake road hands every cargo command it spawns for
/// the image (issue 1712): one `[env]` table, no `force`.
///
/// Values are TOML strings, so any byte a value can hold is escaped by the
/// serializer rather than by a cmake `string(REPLACE)`.
///
/// With a declared `opt_level`, also a `[profile.<name>]` row for every
/// profile the configure may select, from the function the cargo road's
/// `nros-cargo.toml` takes them from
/// ([`nros_cargo_profile::profile_overrides`]): these roads pick the profile
/// from `CMAKE_BUILD_TYPE` later, and a `--config` file outranks the
/// `CARGO_PROFILE_*` definition Corrosion is given, key for key.
#[must_use]
pub fn image_env_config(
    rows: &std::collections::BTreeMap<String, String>,
    forced: &std::collections::BTreeMap<String, String>,
    opt_level: Option<nros_cargo_profile::OptLevel>,
) -> String {
    let mut env = toml::Table::new();
    for (k, v) in rows {
        env.insert(k.clone(), toml::Value::String(v.clone()));
    }
    // Issue 2692 -- the arch C-flag rows, `force`d: each already holds the
    // user's value cc-rs would have read, merged after the profile.
    for (k, v) in forced {
        let mut row = toml::Table::new();
        row.insert("value".to_string(), toml::Value::String(v.clone()));
        row.insert("force".to_string(), toml::Value::Boolean(true));
        env.insert(k.clone(), toml::Value::Table(row));
    }
    let mut doc = toml::Table::new();
    if !env.is_empty() || opt_level.is_none() {
        doc.insert("env".to_string(), toml::Value::Table(env));
    }
    // GitHub #7712 -- the image's declared optimisation level.
    let overrides = nros_cargo_profile::profile_overrides(opt_level);
    let mut profiles = toml::Table::new();
    for (name, s) in &overrides {
        let v = match s.value.parse::<i64>() {
            Ok(i) => toml::Value::Integer(i),
            Err(_) => toml::Value::String(s.value.to_string()),
        };
        let mut t = toml::Table::new();
        t.insert(s.key.to_string(), v);
        profiles.insert((*name).to_string(), toml::Value::Table(t));
    }
    let profile_note = if profiles.is_empty() {
        ""
    } else {
        doc.insert("profile".to_string(), toml::Value::Table(profiles));
        "# `[profile.*]`: the image's `opt_level`, over every profile this configure\n\
         # may select; a `--config` file outranks the CARGO_PROFILE_* definition.\n"
    };
    format!(
        "# GENERATED by nros (`ws leaf-system --image-env-out`, `build`) -- do not edit.\n\
         # This image's own layers from its system.toml: what `transport` implies, then\n\
         # `[image.<id>] env` (the APP rung). Those rows are not `force`d, so a variable\n\
         # the calling shell exports still wins, as on the cargo road. The arch C-flag\n\
         # rows are forced, with the caller's own value merged into them.\n{profile_note}{}",
        toml::to_string(&doc).expect("a table of strings serializes")
    )
}

/// Write [`image_env_config`] to `out` when there are rows or a declared
/// `opt_level` (only if the bytes differ, so an unchanged image leaves no new
/// mtime for an edge to see), or remove a stale one when there is neither.
/// Returns the path when written.
pub fn write_image_env(
    out: &std::path::Path,
    rows: &std::collections::BTreeMap<String, String>,
    forced: &std::collections::BTreeMap<String, String>,
    opt_level: Option<nros_cargo_profile::OptLevel>,
) -> Result<Option<PathBuf>> {
    if rows.is_empty() && forced.is_empty() && opt_level.is_none() {
        match std::fs::remove_file(out) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(eyre!("removing stale {}: {e}", out.display())),
        }
        return Ok(None);
    }
    let body = image_env_config(rows, forced, opt_level);
    if std::fs::read_to_string(out).ok().as_deref() != Some(body.as_str()) {
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| eyre!("{}: {e}", dir.display()))?;
        }
        std::fs::write(out, body).map_err(|e| eyre!("{}: {e}", out.display()))?;
    }
    Ok(Some(out.to_path_buf()))
}

/// The cmake BOARD MODULE a board builds with (phase-484 W4f): its
/// descriptor's `cmake_module`, so a leaf may name its board by any alias.
/// A board no single descriptor claims, or one that states no module, is
/// passed through verbatim — the platform module then refuses a missing file
/// exactly as it always has.
pub fn cmake_board_module(catalog: Option<&BoardCatalog>, board: &str) -> String {
    let Some(catalog) = catalog else {
        return board.to_string();
    };
    match catalog.resolve_deploy(board) {
        DeployResolution::Board(d) => d.cmake_module.clone().unwrap_or_else(|| board.to_string()),
        _ => board.to_string(),
    }
}

/// The board PROVIDER module the cmake road prints as `NROS_LEAF_CMAKE_BOARD`
/// (phase-517 W2): [`cmake_board_module`], or EMPTY when the board IS its
/// platform — `linux`, `zephyr`, whose module is the platform module itself
/// and which name no `cmake/board/nano-ros-board-<x>.cmake`.
///
/// Decided over the RESOLVED values, never over the authored word. The cmake
/// reader used to compare the authored board with the deploy token, so an
/// alias that happens to spell its platform (`freertos`, `nuttx`,
/// `baremetal` — exactly what `nros new --platform <p>` wrote) emptied the
/// board and the configure looked for `nano-ros-board-.cmake`.
pub fn cmake_board_provider(catalog: Option<&BoardCatalog>, board: &str) -> String {
    let module = cmake_board_module(catalog, board);
    if module == deploy_token(catalog, board) {
        String::new()
    } else {
        module
    }
}

/// The C/C++ deploy token (the `NROS_PLATFORM` axis) a board implies:
/// its descriptor's platform FAMILY (`PlatformKind::cmake_deploy`). A board
/// no single descriptor claims, or one whose platform has no C/C++ module, is
/// passed through verbatim, so the platform module reports it the way it
/// reports any unknown deploy today.
pub fn deploy_token(catalog: Option<&BoardCatalog>, board: &str) -> String {
    let Some(catalog) = catalog else {
        return board.to_string();
    };
    match catalog.resolve_deploy(board) {
        DeployResolution::Board(d) => d
            .platform
            .cmake_deploy()
            .map_or_else(|| board.to_string(), str::to_string),
        _ => board.to_string(),
    }
}

/// The `KEY=VALUE` rows, every key always present (empty when unset) so a
/// consumer never has to distinguish "absent" from "not printed".
///
/// `NROS_LEAF_SETTINGS` is where `nros sync` / `nros build` write this leaf's
/// generated cargo settings (phase-445 W4b, `cmd::leaf_settings`), empty for a
/// leaf that road does not build (a C/C++ leaf, a Zephyr one). The fixture
/// lane and its staleness probe read it here rather than re-deriving the path.
///
/// `NROS_LEAF_IMAGE_ENV` is the cargo config `--image-env-out` wrote (issue
/// 1712), empty when none was asked for or the image states nothing.
pub fn rows(
    leaf: &LeafSystem,
    deploy: &str,
    settings: Option<&std::path::Path>,
    image_env: Option<&std::path::Path>,
    image_net: Option<&str>,
) -> Vec<(&'static str, String)> {
    let s = |v: &Option<String>| v.clone().unwrap_or_default();
    let net = &leaf.network;
    vec![
        (
            "NROS_LEAF_SETTINGS",
            settings
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        ),
        (
            "NROS_LEAF_IMAGE_ENV",
            image_env
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        ),
        ("NROS_LEAF_ORIGIN", leaf.origin_path().display().to_string()),
        ("NROS_LEAF_IMAGE", s(&leaf.image)),
        ("NROS_LEAF_BOARD", s(&leaf.board)),
        ("NROS_LEAF_DEPLOY", deploy.to_string()),
        ("NROS_LEAF_RMW", s(&leaf.rmw)),
        // Issue 2087 — the image's declared edition, empty when nothing states
        // one. Both readers apply it as `NROS_ROS_EDITION`: the cmake road's
        // leaf read (`NanoRosPackageXml.cmake`) and the Zephyr module hook
        // (`nros_image_kconfig.cmake`, phase-530 Ruling R34).
        ("NROS_LEAF_ROS_EDITION", s(&leaf.ros_edition)),
        (
            "NROS_LEAF_DOMAIN_ID",
            net.domain_id.map(|d| d.to_string()).unwrap_or_default(),
        ),
        ("NROS_LEAF_LOCATOR", s(&net.locator)),
        // RFC-0103 D10f (phase-497 W2) — the image's resolved network, the
        // text `nros_board_net_c` renders the C initializer from. Empty when
        // the image states no interface. It replaced ~~`NROS_LEAF_IP`~~ /
        // `_GATEWAY` / `_NETMASK`, which nothing on the cmake road read.
        (
            "NROS_LEAF_IMAGE_NET",
            image_net.unwrap_or_default().to_string(),
        ),
        ("NROS_LEAF_TRANSPORT", s(&net.transport)),
    ]
}

/// phase-481 W3 -- the image's `conf` fragments as absolute paths, printed as
/// `NROS_LEAF_CONF` (`;`-separated, empty when it names none).
///
/// Only a single-package LEAF answers: its fragments sit beside its
/// `system.toml`, which is also the west application, so a name resolves
/// against that one directory. A workspace BRINGUP answers nothing here — on
/// that road `nros build` resolves an image's `conf` itself (the board config
/// directory first, RFC-0085 D4) and passes it as `EXTRA_CONF_FILE`, so the
/// Zephyr module must not add it a second time.
///
/// A named fragment that does not exist is an ERROR naming the row, never a
/// silent skip: Zephyr would not complain about a fragment nobody passed it,
/// and the image would build without the networking its RMW needs.
pub fn leaf_conf_paths(leaf: &LeafSystem) -> Result<Vec<PathBuf>, String> {
    let leaf_system::Origin::SystemToml(path) = &leaf.origin else {
        return Ok(Vec::new());
    };
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    leaf.conf
        .iter()
        .map(|name| {
            let p = dir.join(name);
            if p.is_file() {
                Ok(p)
            } else {
                Err(format!(
                    "{}: `[image.{}] conf` names `{name}`, which does not exist ({})",
                    path.display(),
                    leaf.image.as_deref().unwrap_or(""),
                    p.display()
                ))
            }
        })
        .collect()
}

/// Issue 1782 -- the Kconfig fragments the leaf's BOARD PACKAGE carries
/// (`prj.conf`, `boards/<flat>.conf` beside its `nros-board.toml`), as
/// absolute paths, printed as `NROS_LEAF_BOARD_CONF`. The module merges them
/// ahead of the application's own conf files, so the leaf's
/// `prj.conf`, its `boards/<board>.conf` and the image's fragments all
/// override its board -- the order `nros build` gives a generated application.
///
/// Before this, a single-package Zephyr leaf got nothing from its board: the
/// rule (`board_projection::board_files`) reached a generated workspace
/// application and a `nano_ros_use_board()` caller, never a leaf. So a board
/// whose network and entropy Kconfig is the whole of its board support
/// (`mps2-an385-zephyr`) had to be spelled by every build of every leaf, by
/// hand, in a path a copied-out leaf does not carry.
///
/// Answers nothing for a workspace BRINGUP (`nros build` passes the board's
/// files there itself), for a board with no `[board.zephyr]` block, for a
/// board this checkout's catalog does not resolve, and for an application
/// that calls `nano_ros_use_board()` itself (it already merges them).
pub fn board_conf_paths(
    leaf: &LeafSystem,
    catalog: Option<&BoardCatalog>,
    root: Option<&std::path::Path>,
    board: &str,
) -> Vec<PathBuf> {
    board_package_files(leaf, catalog, root, board)
        .map(|f| f.conf_files())
        .unwrap_or_default()
}

/// phase-524 W3 -- the devicetree overlay the leaf's BOARD PACKAGE carries
/// (`boards/<flat>.overlay` beside its `nros-board.toml`), printed as
/// `NROS_LEAF_DTC_OVERLAY`. The module applies it ahead of the application's
/// own overlays, so the application overrides its board. Answers nothing
/// exactly where
/// [`board_conf_paths`] does.
///
/// Issue 1782 gave a leaf its board's Kconfig and stopped there, so a board
/// whose CONSOLE is a devicetree choice got its conf and not its overlay:
/// `nucleo-f767zi-zephyr` moves the console off USART3 because USART3 carries
/// the zenoh link, and a leaf image for it built with both on one UART.
pub fn board_overlay_paths(
    leaf: &LeafSystem,
    catalog: Option<&BoardCatalog>,
    root: Option<&std::path::Path>,
    board: &str,
) -> Vec<PathBuf> {
    board_package_files(leaf, catalog, root, board)
        .and_then(|f| f.board_overlay)
        .into_iter()
        .collect()
}

/// The board package files a single-package leaf's image gets from its board
/// (the shared rule of [`board_conf_paths`] and [`board_overlay_paths`]).
fn board_package_files(
    leaf: &LeafSystem,
    catalog: Option<&BoardCatalog>,
    root: Option<&std::path::Path>,
    board: &str,
) -> Option<crate::orchestration::board_projection::BoardFiles> {
    let leaf_system::Origin::SystemToml(path) = &leaf.origin else {
        return None;
    };
    let (Some(catalog), Some(root)) = (catalog, root) else {
        return None;
    };
    let descriptor = crate::cmd::board_facts::resolve_board(catalog, board)?;
    descriptor.zephyr.as_ref()?;
    let calls_use_board = path
        .parent()
        .and_then(|d| std::fs::read_to_string(d.join("CMakeLists.txt")).ok())
        .is_some_and(|cmake| {
            cmake
                .lines()
                .map(|l| l.split('#').next().unwrap_or(""))
                .any(|l| l.contains("nano_ros_use_board("))
        });
    if calls_use_board {
        return None;
    }
    let dir = crate::orchestration::board_projection::descriptor_dir(descriptor, root)?;
    Some(crate::orchestration::board_projection::board_files(
        &descriptor.west_build_board(board),
        &dir,
    ))
}

/// Issue 2157 -- the Zephyr snippets the image's BOARD names
/// (`[board.zephyr] snippets`), in the order it names them.
///
/// Empty for a board the catalog does not resolve and for one with no
/// `[board.zephyr]` block, as [`board_conf_paths`] is.
pub fn board_snippets(catalog: Option<&BoardCatalog>, board: &str) -> Vec<String> {
    catalog
        .and_then(|c| crate::cmd::board_facts::resolve_board(c, board))
        .and_then(|d| d.zephyr.as_ref())
        .map(|z| z.snippets.clone())
        .unwrap_or_default()
}

/// Issue 2200 -- a `;`-joined row value the cmake readers turn back into a
/// list. An item holding a `;` would come back as two items, one holding a
/// line break would end the row early, and one holding an unbalanced bracket
/// would merge every item after it (cmake list splitting honours bracket
/// nesting). Each is refused, naming the row and the item, rather than
/// printed into a value no reader can take apart again.
pub fn cmake_list_row(row: &str, items: &[String]) -> Result<String, String> {
    for item in items {
        let open = item.matches('[').count();
        let close = item.matches(']').count();
        if item.contains(';') || item.contains('\n') || item.contains('\r') || open != close {
            return Err(format!(
                // See issue 2200.
                "{row}: `{item}` holds a `;`, a line break or an unbalanced bracket, which \
                 a cmake list cannot carry as one item -- rename it"
            ));
        }
    }
    Ok(items.join(";"))
}

/// Issue 2179 -- `Some(<the board package's west board>)` when the image's
/// board package does NOT describe the build's `west_board`
/// ([`crate::orchestration::board_descriptor::BoardDescriptor::builds_west_board`]), so its snippets and conf files
/// must stay out of it. `None` when it does, when no west board was given, and
/// for a board the catalog does not resolve (which contributes nothing anyway).
pub fn board_not_applied(
    catalog: Option<&BoardCatalog>,
    board: &str,
    west_board: Option<&str>,
) -> Option<String> {
    let west = west_board?;
    let d = crate::cmd::board_facts::resolve_board(catalog?, board)?;
    (!d.builds_west_board(west)).then(|| d.zephyr_board().unwrap_or_default().to_string())
}

/// The board catalog for `dir`: this checkout's boards and
/// `$NROS_EXTRA_BOARD_PATH`, plus -- when `dir` sits in a workspace -- the
/// board packages that workspace carries (issue 2157). Without the third, a
/// customer's own `src/<board>/nros-board.toml` resolves for `nros build` and
/// not here, so the module hook would build its image without the board's
/// snippets or conf files.
/// Every image `dir/system.toml` declares, and those whose board resolves to
/// a POSIX platform, each sorted by id. An image whose board the catalog
/// cannot resolve is not a host image: the question is whether a native
/// configure could be building it, and it could not.
pub(crate) fn host_images(
    dir: &std::path::Path,
    catalog: Option<&BoardCatalog>,
) -> Result<(Vec<String>, Vec<String>)> {
    let system_toml = dir.join(leaf_system::SYSTEM_TOML);
    if !system_toml.is_file() {
        return Ok((Vec::new(), Vec::new()));
    }
    let text = nros_system_include::read_to_string(&system_toml)
        .map_err(|e| eyre!("reading {}: {e}", system_toml.display()))?;
    let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
        toml::from_str(&text).map_err(|e| eyre!("parsing {}: {e}", system_toml.display()))?;
    let mut all = Vec::new();
    let mut host = Vec::new();
    for (id, img) in crate::cmd::build::effective_images(&sys) {
        let img = match &sys.image_defaults {
            Some(base) => img.with_base(base),
            None => img,
        };
        let is_host = img
            .board
            .as_deref()
            .and_then(|b| catalog.and_then(|c| c.resolve(b, "")))
            .is_some_and(|d| {
                d.platform == crate::orchestration::board_descriptor::PlatformKind::Posix
            });
        if is_host {
            host.push(id.clone());
        }
        all.push(id);
    }
    Ok((all, host))
}

pub(crate) fn load_catalog(root: &std::path::Path, dir: &std::path::Path) -> Option<BoardCatalog> {
    // Issue 2637 -- the one shared lookup, not a copy of it.
    crate::cmd::board::catalog_for_dir(root, dir).ok()
}

/// `nros ws qemu-nic`.
#[derive(Debug, clap::Args)]
pub struct QemuNicArgs {
    /// The leaf package directory.
    pub path: PathBuf,
    /// Which `[image.<id>]` (default: the leaf's default image).
    #[arg(long)]
    pub image: Option<String>,
    /// The board's QEMU NIC model (`lan9118`, `open_eth`, …).
    #[arg(long)]
    pub model: String,
    /// The interface (default: the image's first).
    #[arg(long)]
    pub interface: Option<String>,
    /// nano-ros checkout holding the board catalog.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
}

/// Print the QEMU `-nic` value for a leaf's image (phase-497 W3).
pub fn qemu_nic(args: QemuNicArgs) -> Result<()> {
    let dir = args
        .path
        .canonicalize()
        .map_err(|e| eyre!("{}: {e}", args.path.display()))?;
    let leaf = match &args.image {
        Some(id) => leaf_system::read_image(&dir, id),
        None => leaf_system::read(&dir),
    }
    .map_err(|e| eyre!(e))?
    .ok_or_else(|| eyre!("{}: declares no deployment", dir.display()))?;
    if leaf.network.net.is_empty() {
        println!("{}", nros_board_facts::image_net::slirp_nic(&args.model));
        return Ok(());
    }
    let board = leaf.board.clone().ok_or_else(|| {
        use crate::diag::{Diag, DiagExt};
        Diag::ImageNoBoard.err(format_args!(
            "{}: names no board",
            leaf.origin_path().display()
        ))
    })?;
    let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path, &dir);
    let catalog = root
        .as_deref()
        .and_then(|r| BoardCatalog::load(r).ok())
        .ok_or_else(|| eyre!("no nano-ros checkout to read the board catalog from"))?;
    let descriptor = crate::cmd::board_facts::resolve_board(&catalog, &board).ok_or_else(|| {
        eyre!(
            "{}",
            crate::cmd::board_facts::unresolved_board(&catalog, &board)
        )
    })?;
    let net = crate::cmd::build::leaf_image_net(descriptor, &board, root.as_deref(), &leaf)
        .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?
        .ok_or_else(|| eyre!("{}: resolved no interface", leaf.origin_path().display()))?;
    let text = net.text();
    let i = match &args.interface {
        Some(name) => nros_board_facts::image_net::interface(&text, name)
            .map_err(|e| eyre!("{e}"))?
            .ok_or_else(|| eyre!("the image has no interface `{name}`"))?,
        None => nros_board_facts::image_net::primary(&text)
            .map_err(|e| eyre!("{e}"))?
            .ok_or_else(|| eyre!("the image resolved no interface"))?,
    };
    let nic = nros_board_facts::image_net::qemu_nic(&i, &args.model)
        .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
    println!("{nic}");
    Ok(())
}

/// Does `dir/system.toml` state a `[sources]` row? Its own text, like the
/// reader of those rows (`nros_build_paths::locate::project_entry`): an
/// included fragment may not set machine paths.
fn states_sources(dir: &std::path::Path) -> bool {
    let Ok(text) = nros_system_include::read_own_text(dir.join("system.toml")) else {
        return false;
    };
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[sources]";
        } else if inside && line.contains('=') && !line.starts_with('#') {
            return true;
        }
    }
    false
}

pub fn run(args: LeafSystemArgs) -> Result<()> {
    let dir = args
        .path
        .canonicalize()
        .map_err(|e| eyre!("{}: {e}", args.path.display()))?;
    if args.host_images {
        let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path, &dir);
        let catalog = root.as_deref().and_then(|r| load_catalog(r, &dir));
        let (all, host) = host_images(&dir, catalog.as_ref())?;
        println!("NROS_LEAF_IMAGES={}", all.join(";"));
        println!("NROS_LEAF_HOST_IMAGES={}", host.join(";"));
        return Ok(());
    }
    let read = match &args.image {
        Some(id) => leaf_system::read_image(&dir, id),
        None => leaf_system::read(&dir),
    };
    let leaf = read.map_err(|e| eyre!(e))?.ok_or_else(|| {
        eyre!(
            // See RFC-0098 D3.
            "{}: declares no deployment — write {} with `[image.<id>] board = \"<board>\"`",
            dir.display(),
            dir.join(leaf_system::SYSTEM_TOML).display()
        )
    })?;
    let mut leaf = leaf;
    if let Some(over) = &args.board {
        leaf.board = Some(over.clone());
    }
    // RFC-0098 D3.
    let board = leaf.board.clone().ok_or_else(|| {
        use crate::diag::{Diag, DiagExt};
        Diag::ImageNoBoard.err(format_args!(
            "{}: names no board",
            leaf.origin_path().display()
        ))
    })?;
    // issue 1641 — the one ladder: the leaf's own checkout comes first, so a
    // linked worktree never answers with the PARENT's.
    let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path, &dir);
    let catalog = root.as_deref().and_then(|r| load_catalog(r, &dir));
    // phase-517 W2 — a board several descriptors claim (`threadx`) is refused
    // here exactly as `nros build` refuses it, naming the candidates. Passed
    // through, it reached the cmake road as its own deploy token and the
    // configure looked for an empty board module.
    if let Some(cat) = catalog.as_ref()
        && let DeployResolution::Ambiguous(_) = cat.resolve_deploy(&board)
    {
        let origin = format!("[image.{}] board", leaf.image.as_deref().unwrap_or(""));
        crate::orchestration::image::resolve_board_id(cat, &origin, &board)
            .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
    }
    // GitHub #6895 -- the image's knobs its board's `[board_config]` block
    // states, under its own: the Kconfig fragment and the cargo rows below
    // both render `leaf.knobs`.
    crate::cmd::board_facts::fold_leaf_site_knobs(&mut leaf, catalog.as_ref())?;
    let deploy = deploy_token(catalog.as_ref(), &board);
    let cmake_board = cmake_board_provider(catalog.as_ref(), &board);
    let mut build_dir: Option<PathBuf> = None;
    let settings = match root.as_deref() {
        Some(r) if leaf_system::is_package_dir(&dir) && args.write_settings => {
            let native_args: Vec<String> = match &args.target_dir {
                Some(t) => vec!["--target-dir".to_string(), t.display().to_string()],
                None => Vec::new(),
            };
            crate::cmd::leaf_settings::write_shared(
                &dir,
                r,
                "nros dev image leaf-system",
                args.image.as_deref(),
                &native_args,
            )?
            .map(|(i, class)| {
                build_dir = class.map(|c| c.build_dir());
                i.config_path
            })
        }
        Some(r) if leaf_system::is_package_dir(&dir) => {
            crate::cmd::leaf_settings::resolve_image(&dir, r, args.image.as_deref())?
                .map(|i| i.config_path)
        }
        _ => None,
    };
    // phase-481 W1 -- the Zephyr road splits the image's rows: those a Kconfig
    // symbol carries go to the fragment, the rest to the `--config` file.
    let (kconfig, env_rows) = match &args.kconfig_out {
        Some(out) => {
            let root = root.as_deref().ok_or_else(|| {
                eyre!(
                    "--kconfig-out: no nano-ros checkout to read {} from (pass --nano-ros-path)",
                    crate::cmd::leaf_kconfig::KCONFIG_FILE
                )
            })?;
            let syms = crate::cmd::leaf_kconfig::KconfigSymbols::load(root)?;
            let language = match &args.language {
                Some(l) => {
                    Some(nros_lang::Language::parse(l).map_err(|e| eyre!("--language: {e}"))?)
                }
                None => crate::cmd::leaf_kconfig::package_language(
                    args.entry_dir.as_deref().unwrap_or(&dir),
                ),
            };
            let mut overrides = std::collections::BTreeMap::new();
            for o in &args.overrides {
                let (id, v) = o
                    .split_once('=')
                    .ok_or_else(|| eyre!("--override {o}: expected ID=VALUE"))?;
                overrides.insert(id.to_string(), v.to_string());
            }
            // phase-581 W3 (RFC-0140 D5/D6) -- the catalog `nros configure`
            // wrote (the hook ran it just before) and the owners this image
            // links: the APP rung below and the board rung check a package's
            // knob against both.
            let ws_root =
                crate::cmd::image_facts::workspace_root_from(&dir).unwrap_or_else(|| dir.clone());
            let pkg = crate::knob_catalog::load_written(&ws_root);
            let platform_word = catalog
                .as_ref()
                .and_then(|cat| crate::cmd::board_facts::resolve_board(cat, &board))
                .map(|d| d.platform.kebab().to_string());
            let linked = crate::knob_catalog::linked_owners(
                leaf.rmw.as_deref(),
                Some(board.as_str()),
                platform_word.as_deref(),
                Some(root),
            );
            // Issue 2194 -- the board's knob rung, every key: Zephyr carries
            // no `NROS_BOARD_TOML`. Only when the board package applies to
            // this build (issues 1782/2179, the condition its conf files and
            // overlay take below).
            let board_rung = if args.board.is_none()
                && board_not_applied(catalog.as_ref(), &board, args.west_board.as_deref()).is_none()
            {
                crate::cmd::leaf_settings::board_rung(
                    catalog.as_ref(),
                    Some(root),
                    &board,
                    crate::cmd::leaf_settings::BoardRungCarries::Every,
                    crate::cmd::leaf_settings::BoardPackages {
                        catalog: pkg.as_ref(),
                        linked: &linked,
                    },
                )?
            } else {
                Default::default()
            };
            // Issue 2372 -- the RMW choice is the backend descriptor's
            // `[rmw.zephyr] module_backend`, through the workspace's provider
            // scan, so an out-of-tree backend resolves here as it does on
            // `nros build`.
            let rmws = crate::orchestration::rmw_index::for_dir(&dir)?;
            // phase-581 W3 (RFC-0140 D5/D6) -- the catalog `nros configure`
            // wrote (the hook ran it just before), so the APP rung renders an
            // out-of-tree package's knob, and one of a package this image
            // does not link is refused.
            if let Some(cat) = &pkg {
                crate::knob_catalog::refuse_unlinked_package_knobs(
                    cat,
                    leaf.image.as_deref().unwrap_or("<id>"),
                    leaf.knobs.keys(),
                    &linked,
                )
                .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
            }
            let r = crate::cmd::leaf_kconfig::render_over(
                &leaf,
                language,
                &syms,
                &overrides,
                &board_rung,
                &rmws,
                pkg.as_ref(),
            )
            .map_err(|e| eyre!(e))?;
            // The RMW choice above is read from the backend's descriptor, so
            // the fragment depends on that file as much as on `system.toml`:
            // one row each, so a configure re-runs when it is edited.
            if let Some(rmw) = leaf.rmw.as_deref()
                && let Ok(resolved) = rmws.resolve(rmw)
            {
                println!(
                    "NROS_LEAF_KCONFIG_INPUT={}",
                    resolved.package_dir.join("nros-rmw.toml").display()
                );
            }
            // phase-581 W8 (RFC-0140 D6) -- the choice member this image
            // selects, and, for a backend that is its own Zephyr module, the
            // module root the hook adds to ZEPHYR_EXTRA_MODULES. Every member
            // this scan knows, so the hook can refuse a conf file that selects
            // another one (Kconfig takes the last assignment silently).
            let member = leaf
                .rmw
                .as_deref()
                .and_then(|rmw| rmws.zephyr_member_of(rmw).ok());
            if let Some(m) = &member {
                println!("NROS_LEAF_ZEPHYR_RMW_MEMBER={}", m.symbol);
                if let Some(root) = &m.module_root {
                    println!("NROS_LEAF_ZEPHYR_MODULE={}", root.display());
                    println!(
                        "NROS_LEAF_KCONFIG_INPUT={}",
                        root.join("zephyr/module.yml").display()
                    );
                }
            }
            let members: Vec<String> = rmws
                .zephyr_members()
                .into_iter()
                .map(|m| m.symbol)
                .collect();
            println!(
                "NROS_LEAF_ZEPHYR_RMW_MEMBERS={}",
                cmake_list_row("NROS_LEAF_ZEPHYR_RMW_MEMBERS", &members).map_err(|e| eyre!(e))?
            );
            let text = crate::cmd::leaf_kconfig::fragment_text(&leaf, &r);
            let written = crate::cmd::leaf_kconfig::write_fragment(out, text.as_deref())?;
            if let Some(d) = &args.kconfig_defaults_out {
                let body = crate::cmd::leaf_kconfig::defaults_text(&leaf, &r);
                crate::cmd::leaf_kconfig::write_fragment(d, Some(&body))?;
                println!("NROS_LEAF_KCONFIG_DEFAULTS={}", d.display());
            }
            if let Some(p) = &args.kconfig_packages_out {
                let cat = pkg
                    .clone()
                    .unwrap_or_else(crate::knob_catalog::Catalog::core);
                let owners: Vec<&str> = linked.iter().map(String::as_str).collect();
                let body =
                    crate::cmd::leaf_kconfig::packages_text(&leaf, &cat, &owners, member.as_ref())
                        .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
                crate::cmd::leaf_kconfig::write_fragment(p, Some(&body))?;
                println!("NROS_LEAF_KCONFIG_PACKAGES={}", p.display());
            }
            (Some(written), r.cargo_rows)
        }
        // Issue 2194 -- the cmake road: the board-only knobs (a typed one
        // reaches its build script through the `NROS_BOARD_TOML` the board
        // facts hand it).
        None => {
            let pkg = crate::knob_catalog::load_written_for(&dir);
            let platform_word = catalog
                .as_ref()
                .and_then(|cat| crate::cmd::board_facts::resolve_board(cat, &board))
                .map(|d| d.platform.kebab().to_string());
            let linked = crate::knob_catalog::linked_owners(
                leaf.rmw.as_deref(),
                Some(board.as_str()),
                platform_word.as_deref(),
                root.as_deref(),
            );
            let board_rung = crate::cmd::leaf_settings::board_rung(
                catalog.as_ref(),
                root.as_deref(),
                &board,
                crate::cmd::leaf_settings::BoardRungCarries::BoardOnly,
                crate::cmd::leaf_settings::BoardPackages {
                    catalog: pkg.as_ref(),
                    linked: &linked,
                },
            )?;
            (
                None,
                crate::cmd::leaf_settings::image_layers_over(&leaf, &board_rung, pkg.as_ref())?,
            )
        }
    };
    // GitHub #6100 -- on the cmake road, a project that states `[sources]`
    // names itself to the cargo commands Corrosion spawns, so a build script
    // that locates a source row (zpico-sys: `zenoh-pico`) reads its project
    // rung. The cargo road writes the same row into `nros-cargo.toml`; the
    // west road passes `-DNROS_WORKSPACE_ROOT`. Only when there is a
    // `[sources]` row to read, so every other image keeps a byte-identical
    // cargo command.
    let env_rows = if kconfig.is_none() && states_sources(&dir) {
        let mut rows = env_rows;
        rows.entry("NROS_WORKSPACE_ROOT".to_string())
            .or_insert_with(|| dir.display().to_string());
        rows
    } else {
        env_rows
    };
    // Phase-568 W2c -- a platform-only knob stated for another platform's
    // image is refused. Not under `--board` (a build for ANOTHER board, the
    // host census): the image's own platform is the one it states knobs for.
    if args.board.is_none()
        && let Some(d) = catalog
            .as_ref()
            .and_then(|cat| crate::cmd::board_facts::resolve_board(cat, &board))
    {
        crate::cmd::leaf_settings::refuse_off_platform_knobs(
            leaf.image.as_deref().unwrap_or("<id>"),
            leaf.knobs.keys(),
            d.platform.kebab(),
        )
        .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
    }
    // Issue 2692 -- the image's arch C flags, through the one carrier.
    let arch_rows = match (catalog.as_ref(), root.as_deref()) {
        (Some(cat), Some(r)) if args.board.is_none() => {
            match crate::cmd::board_facts::resolve_board(cat, &board) {
                Some(d) => crate::builder::cargo_config::arch_cflags_env_for(r, d, "nros")
                    .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?,
                None => Default::default(),
            }
        }
        _ => Default::default(),
    };
    // GitHub #7712 -- the image's declared optimisation level, checked.
    let opt_level = crate::cmd::leaf_settings::leaf_opt_level(&leaf)?;
    // GitHub #7713 -- a forced arch row outranks the `CFLAGS` /
    // `CFLAGS_<triple>` the configure's cargo environment carries the C path
    // maps in, so the maps join the row here, by the same rule
    // (`builder::path_maps`). Only an image with arch rows changes: Zephyr's
    // platform states no arch profile, and its cc-rs rows stay the module's
    // own (`NanoRosStackFloor.cmake`).
    let mut arch_rows = arch_rows;
    if !arch_rows.is_empty() {
        let ws =
            crate::cmd::new_workspace::enclosing_workspace(&dir).unwrap_or_else(|| dir.clone());
        crate::builder::path_maps::merge_into_forced_cc_rows(
            &crate::builder::path_maps::PathMaps::for_build(root.as_deref(), Some(&ws)),
            &mut arch_rows,
        );
    }
    let image_env = match &args.image_env_out {
        Some(out) => write_image_env(out, &env_rows, &arch_rows, opt_level)?,
        None => None,
    };
    // Issue 2179 -- the board package's Zephyr facts (its conf files and
    // snippets) describe ITS west board. A build given another one (a harness
    // building a `board = "zephyr"` image for mps2/an385) gets neither, and
    // the row says which board they were for.
    let not_applied = board_not_applied(catalog.as_ref(), &board, args.west_board.as_deref());
    let board_applies = args.board.is_none() && not_applied.is_none();
    // Issue 1782 -- the board package's fragments. Not under `--board`: that
    // answers for ANOTHER board (the host census), whose build is not a Zephyr
    // one. #6107 -- their own row, `NROS_LEAF_BOARD_CONF`: the module
    // merges them AHEAD of the application's CONF_FILE, so the leaf's
    // `prj.conf` and `boards/<board>.conf` override its board, while the
    // image's fragments (`NROS_LEAF_CONF`) stay extras that override both.
    let board_conf = if board_applies {
        board_conf_paths(&leaf, catalog.as_ref(), root.as_deref(), &board)
    } else {
        Vec::new()
    };
    let mut conf = leaf_conf_paths(&leaf).map_err(|e| eyre!(e))?;
    // phase-524 W3 -- and the board package's devicetree overlay, on the same
    // condition.
    let overlays = if board_applies {
        board_overlay_paths(&leaf, catalog.as_ref(), root.as_deref(), &board)
    } else {
        Vec::new()
    };
    // Issue 2043 -- `--board` answers for ANOTHER board than the image's (the
    // host census build of an RTOS leaf), and the image's board network files
    // are its own board's: the host owns the host's network. Resolving them
    // against the host board refuses them, so a leaf with a network file
    // could never be censused.
    let image_net = if leaf.network.net.is_empty() || args.board.is_some() {
        None
    } else {
        let catalog = catalog.as_ref().ok_or_else(|| {
            eyre!(
                "{}: names a board network file in `os_config`, and resolving it needs the board catalog — no \
                 nano-ros checkout found (pass --nano-ros-path)",
                leaf.origin_path().display()
            )
        })?;
        let descriptor =
            crate::cmd::board_facts::resolve_board(catalog, &board).ok_or_else(|| {
                eyre!(
                    "{}",
                    crate::cmd::board_facts::unresolved_board(catalog, &board)
                )
            })?;
        let net = crate::cmd::build::leaf_image_net(descriptor, &board, root.as_deref(), &leaf)
            .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
        // The same file the cargo road writes, so a launcher finds a C/C++
        // leaf's network where it finds a Rust one's (phase-497 W3).
        if let (Some(n), Some(id)) = (&net, leaf.image.as_deref()) {
            crate::orchestration::image_net::write(&dir.join("build"), id, n)
                .map_err(|e| eyre!("{e}"))?;
        }
        // Issue 2679 -- a Zephyr leaf's board network file, rendered into
        // `NET_CONFIG_*` and appended LAST to `NROS_LEAF_CONF` (after the
        // board's and the leaf's own fragments), the order `nros build` gives
        // a workspace image. A bringup answers no `conf` here (`nros build`
        // passes it), so nor this.
        if let (Some(n), leaf_system::Origin::SystemToml(_)) = (&net, &leaf.origin)
            && board_applies
            && descriptor.platform == crate::orchestration::board_descriptor::PlatformKind::Zephyr
        {
            let id = leaf.image.as_deref().unwrap_or("default");
            let own = leaf_conf_paths(&leaf).map_err(|e| eyre!(e))?;
            let path = crate::cmd::build::zephyr_net_fragment(
                descriptor,
                &board,
                root.as_deref(),
                id,
                n,
                &own,
                &leaf.os_config,
                &dir.join("build"),
            )
            .map_err(|e| eyre!("{}: {e}", leaf.origin_path().display()))?;
            conf.push(path);
        }
        net.map(|n| n.text())
    };
    for (k, v) in rows(
        &leaf,
        &deploy,
        settings.as_deref(),
        image_env.as_deref(),
        image_net.as_deref(),
    ) {
        println!("{k}={v}");
    }
    if let Some(b) = &build_dir {
        println!("NROS_LEAF_BUILD_DIR={}", b.display());
    }
    println!("NROS_LEAF_CMAKE_BOARD={cmake_board}");
    let board_conf: Vec<String> = board_conf.iter().map(|p| p.display().to_string()).collect();
    println!(
        "NROS_LEAF_BOARD_CONF={}",
        cmake_list_row("NROS_LEAF_BOARD_CONF", &board_conf).map_err(|e| eyre!(e))?
    );
    let conf: Vec<String> = conf.iter().map(|p| p.display().to_string()).collect();
    println!(
        "NROS_LEAF_CONF={}",
        cmake_list_row("NROS_LEAF_CONF", &conf).map_err(|e| eyre!(e))?
    );
    println!(
        "NROS_LEAF_DTC_OVERLAY={}",
        overlays
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";")
    );
    // Issue 2157 -- the board's snippets, for a leaf AND a bringup: unlike its
    // conf files, `nros build` passes none itself, so the module hook is the
    // one carrier on every road. Not under `--board`, for 1782's reason.
    let snippets = if board_applies {
        board_snippets(catalog.as_ref(), &board)
    } else {
        Vec::new()
    };
    println!(
        "NROS_LEAF_SNIPPET={}",
        cmake_list_row("NROS_LEAF_SNIPPET", &snippets).map_err(|e| eyre!(e))?
    );
    println!(
        "NROS_LEAF_BOARD_NOT_APPLIED={}",
        not_applied.unwrap_or_default()
    );
    // Issue 2073 -- the parameter files `NROS_CPP_BAKED_ROS_ARGS` carries the
    // text of, one row each, so a configure re-runs when one is edited.
    let origin_dir = leaf
        .origin_path()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();
    for name in &leaf.params_files {
        println!(
            "NROS_LEAF_ROS_ARGS_INPUT={}",
            origin_dir.join(name).display()
        );
    }
    if let Some(written) = kconfig {
        println!(
            "NROS_LEAF_KCONFIG={}",
            written.map(|p| p.display().to_string()).unwrap_or_default()
        );
        for (k, v) in &env_rows {
            println!("NROS_LEAF_IMAGE_ENV_ROW={k}={v}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub #6100 -- only a `[sources]` table with a row counts; a commented
    /// row, an empty table or another table's keys do not.
    #[test]
    fn states_sources_reads_only_a_sources_row() {
        let td = tempfile::tempdir().unwrap();
        let w = |t: &str| std::fs::write(td.path().join("system.toml"), t).unwrap();
        w("[system]\nname = \"x\"\n");
        assert!(!states_sources(td.path()));
        w("[sources]\n# nano-ros = \"../n\"\n[tools]\nx = \"y\"\n");
        assert!(!states_sources(td.path()));
        w("[sources]\nzenoh-pico = \"../zp\"\n");
        assert!(states_sources(td.path()));
    }

    /// GitHub #5405 -- which images a native workspace configure could be
    /// building: a board-only bringup has none, so its per-image rows are not
    /// that configure's to lose; a bringup with a `linux` image has it.
    #[test]
    fn host_images_are_the_images_on_a_posix_board() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let catalog = BoardCatalog::load(&root).expect("board catalog");
        let dir = crate::test_support::scratch_dir("leaf-system-host-images");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let toml = dir.join("system.toml");

        std::fs::write(
            &toml,
            "[system]\nname = \"island\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.zephyr]\nboard = \"zephyr\"\n\n[image.zephyr.knobs.memory]\nheap_bytes = 4096\n\n\
             [image.qemu]\nboard = \"mps2-an385-freertos\"\n",
        )
        .unwrap();
        let (all, host) = host_images(&dir, Some(&catalog)).unwrap();
        assert_eq!(all, ["qemu", "zephyr"]);
        assert!(host.is_empty(), "{host:?}");

        std::fs::write(
            &toml,
            "[system]\nname = \"island\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.zephyr]\nboard = \"zephyr\"\n\n[image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        let (all, host) = host_images(&dir, Some(&catalog)).unwrap();
        assert_eq!(all, ["linux", "zephyr"]);
        assert_eq!(host, ["linux"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 2179 -- the generic `zephyr` board package (native_sim) gives an
    /// mps2/an385 build none of its Zephyr facts, and still gives them to a
    /// native_sim one -- including the NSOS snippet.
    #[test]
    fn the_generic_board_package_answers_only_for_native_sim() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let catalog = BoardCatalog::load(&root).expect("board catalog");
        let c = Some(&catalog);
        assert_eq!(
            board_not_applied(c, "zephyr", Some("mps2/an385")).as_deref(),
            Some("native_sim/native/64")
        );
        assert_eq!(
            board_not_applied(c, "zephyr", Some("mps2_an385")).as_deref(),
            Some("native_sim/native/64")
        );
        assert_eq!(
            board_not_applied(c, "zephyr", Some("native_sim/native/64")),
            None
        );
        assert_eq!(board_not_applied(c, "zephyr", None), None);
        assert!(board_snippets(c, "zephyr").iter().any(|s| s == "nros-nsos"));
    }

    /// Issue 2194 -- `nros ws leaf-system` with every output off; a case
    /// turns on the road it is about.
    fn args(dir: &std::path::Path) -> LeafSystemArgs {
        LeafSystemArgs {
            path: dir.to_path_buf(),
            nano_ros_path: Some(crate::cmd::leaf_settings::board_rung_tests::repo()),
            board: None,
            west_board: None,
            image_env_out: None,
            image: Some("t".to_string()),
            write_settings: false,
            target_dir: None,
            kconfig_out: None,
            kconfig_defaults_out: None,
            kconfig_packages_out: None,
            overrides: Vec::new(),
            language: Some("c".to_string()),
            entry_dir: None,
            host_images: false,
        }
    }

    /// The `default` `Kconfig.from-system-toml` gives `symbol`, if any.
    fn kconfig_default(text: &str, symbol: &str) -> Option<String> {
        let head = format!("config {symbol}\n");
        let body = &text[text.find(&head)? + head.len()..];
        body.lines()
            .take_while(|l| l.starts_with("    "))
            .find_map(|l| l.trim().strip_prefix("default "))
            .map(str::to_string)
    }

    /// Issue 2692, the cmake and west roads: their image-env file carries the
    /// arch C-flag rows `force`d beside the image's plain rows, and a file
    /// with only arch rows is still written.
    #[test]
    fn the_image_env_file_carries_the_arch_cflags_forced() {
        let td = tempfile::tempdir().unwrap();
        let out = td.path().join("image-env.toml");
        let mut forced = std::collections::BTreeMap::new();
        forced.insert(
            "CFLAGS_armv7r_none_eabihf".to_string(),
            "-mcpu=cortex-r5".to_string(),
        );
        let mut rows = std::collections::BTreeMap::new();
        rows.insert("NROS_ZENOH_MAX_SUBSCRIBERS".to_string(), "3".to_string());
        for plain in [rows.clone(), Default::default()] {
            assert!(
                write_image_env(&out, &plain, &forced, None)
                    .unwrap()
                    .is_some()
            );
            let doc: toml::Table = toml::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
            let env = doc["env"].as_table().unwrap();
            assert_eq!(
                env["CFLAGS_armv7r_none_eabihf"]["force"].as_bool(),
                Some(true)
            );
            assert_eq!(
                env["CFLAGS_armv7r_none_eabihf"]["value"].as_str(),
                Some("-mcpu=cortex-r5")
            );
            assert_eq!(
                env.get("NROS_ZENOH_MAX_SUBSCRIBERS")
                    .and_then(|v| v.as_str()),
                (!plain.is_empty()).then_some("3")
            );
        }
    }

    /// The cmake and west roads' image-env file carries a declared
    /// `opt_level` as a `[profile.<name>] opt-level` row for `dev`, `release`
    /// and every preset, so whichever profile the configure picks from
    /// `CMAKE_BUILD_TYPE` gets it; with only the level stated the file is
    /// still written, and with nothing stated there is no file.
    #[test]
    fn the_image_env_file_carries_the_opt_level_for_every_profile() {
        let td = tempfile::tempdir().unwrap();
        let out = td.path().join("image-env.toml");
        let none = std::collections::BTreeMap::new();
        let mut rows = std::collections::BTreeMap::new();
        rows.insert("NROS_ZENOH_MAX_SUBSCRIBERS".to_string(), "3".to_string());
        for plain in [rows, none.clone()] {
            let path = write_image_env(&out, &plain, &none, Some(nros_cargo_profile::OptLevel::Z))
                .unwrap()
                .expect("an opt_level alone is a reason to write the file");
            let doc: toml::Table =
                toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let mut names: Vec<&str> = vec!["dev", "release"];
            names.extend(nros_cargo_profile::PRESETS.iter().map(|p| p.name));
            for name in names {
                assert_eq!(
                    doc["profile"][name]["opt-level"].as_str(),
                    Some("z"),
                    "[profile.{name}] in {doc}"
                );
            }
            assert_eq!(
                doc.get("env")
                    .and_then(|e| e.get("NROS_ZENOH_MAX_SUBSCRIBERS"))
                    .and_then(|v| v.as_str()),
                (!plain.is_empty()).then_some("3")
            );
        }
        let text = image_env_config(&none, &none, Some(nros_cargo_profile::OptLevel::O2));
        let doc: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(doc["profile"]["release"]["opt-level"].as_integer(), Some(2));
        // Nothing stated: no file, and no profile row in what would be written.
        assert_eq!(write_image_env(&out, &none, &none, None).unwrap(), None);
        assert!(!out.exists());
        assert!(!image_env_config(&none, &none, None).contains("[profile"));
    }

    /// Both leaf roads take `[image.<id>] opt_level` from the leaf's
    /// system.toml into the image-env file, and a level cargo does not accept
    /// stops the configure naming the file and the choices.
    #[test]
    fn both_leaf_roads_carry_the_declared_opt_level() {
        let td = leaf_dir(
            "[image.t]\nboard = \"mps3-an536-freertos\"\nrmw = \"zenoh\"\nopt_level = \"z\"\n",
        );
        let out = td.path().join("out");
        let read = |f: &std::path::Path| -> toml::Table {
            toml::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
        };
        let cmake = out.join("cmake.toml");
        run(LeafSystemArgs {
            image_env_out: Some(cmake.clone()),
            ..args(td.path())
        })
        .expect("the cmake road renders");
        let west = out.join("west.toml");
        run(LeafSystemArgs {
            image_env_out: Some(west.clone()),
            kconfig_out: Some(out.join("frag.conf")),
            ..args(td.path())
        })
        .expect("the west road renders");
        for f in [&cmake, &west] {
            let doc = read(f);
            assert_eq!(
                doc["profile"]["nros-minsizerel"]["opt-level"].as_str(),
                Some("z"),
                "{}: {doc}",
                f.display()
            );
            assert_eq!(doc["profile"]["dev"]["opt-level"].as_str(), Some("z"));
        }

        let bad = leaf_dir(
            "[image.t]\nboard = \"mps3-an536-freertos\"\nrmw = \"zenoh\"\nopt_level = \"fast\"\n",
        );
        let err = run(LeafSystemArgs {
            image_env_out: Some(bad.path().join("out/cmake.toml")),
            ..args(bad.path())
        })
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("system.toml") && err.contains("`[image.t]`") && err.contains("\"fast\""),
            "{err}"
        );
        assert!(err.contains("0, 1, 2, 3, \"s\", \"z\""), "{err}");
    }

    /// Issue 2692 -- both leaf roads (the cmake road's image-env file and the
    /// west road's, written beside its Kconfig fragment) take an R-profile
    /// image's arch C flags from the one carrier, forced; `--board` (a build
    /// for ANOTHER board, the host census) takes none.
    #[test]
    fn both_leaf_roads_carry_the_image_arch_cflags() {
        let td = leaf_dir("[image.t]\nboard = \"mps3-an536-freertos\"\nrmw = \"zenoh\"\n");
        let out = td.path().join("out");
        let key = "CFLAGS_armv8r_none_eabihf";
        let read = |f: &std::path::Path| -> toml::Table {
            toml::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
        };
        // The cmake road.
        let cmake = out.join("cmake.toml");
        run(LeafSystemArgs {
            image_env_out: Some(cmake.clone()),
            ..args(td.path())
        })
        .expect("the cmake road renders");
        let doc = read(&cmake);
        assert_eq!(doc["env"][key]["force"].as_bool(), Some(true), "{doc}");
        assert!(
            doc["env"][key]["value"]
                .as_str()
                .unwrap()
                .contains("-mcpu=cortex-r52"),
            "{doc}"
        );
        // GitHub #7713 -- the C path maps join the forced row, after the
        // arch flags, or the row would shadow them.
        let v = doc["env"][key]["value"].as_str().unwrap();
        let map = v
            .find("-fmacro-prefix-map=")
            .expect("the row carries the path maps");
        assert!(v.find("-mcpu=cortex-r52").unwrap() < map, "{v}");
        assert!(
            doc["env"]["CXXFLAGS_armv8r_none_eabihf"].is_table(),
            "{doc}"
        );
        // The west road: the same file, written by the fragment's run.
        let west = out.join("west.toml");
        run(LeafSystemArgs {
            image_env_out: Some(west.clone()),
            kconfig_out: Some(out.join("frag.conf")),
            ..args(td.path())
        })
        .expect("the west road renders");
        assert_eq!(read(&west)["env"][key], doc["env"][key]);
        // Another board's build takes none of this image's flags.
        let other = out.join("other.toml");
        run(LeafSystemArgs {
            image_env_out: Some(other.clone()),
            board: Some("linux".to_string()),
            ..args(td.path())
        })
        .ok();
        assert!(
            !other.exists() || read(&other)["env"].get(key).is_none(),
            "a --board build took the image's arch flags"
        );
    }

    /// Issue 2194 -- a board's `[knobs]` reaches a Zephyr image (as a Kconfig
    /// `default`, the one carrier that road has) and a cmake image (in its
    /// image-env file), and the image's own knob wins over the board's.
    #[test]
    fn a_board_knob_reaches_the_zephyr_and_cmake_leaf_roads() {
        use crate::cmd::leaf_settings::{BoardRungCarries, board_rung_tests};
        let board = board_rung_tests::BOARD;
        for image_knob in [false, true] {
            let td = leaf_dir(&format!(
                "[image.t]\nboard = \"{board}\"\nrmw = \"zenoh\"\n{}",
                if image_knob {
                    "\n[image.t.knobs.entity]\nmax_subscribers = 3\n"
                } else {
                    ""
                }
            ));
            let out = td.path().join("out");
            let defaults = out.join("Kconfig.from-system-toml");
            run(LeafSystemArgs {
                kconfig_out: Some(out.join("frag.conf")),
                kconfig_defaults_out: Some(defaults.clone()),
                kconfig_packages_out: None,
                ..args(td.path())
            })
            .expect("the Zephyr road renders");
            let text = std::fs::read_to_string(&defaults).unwrap();
            for (env, value) in board_rung_tests::expected(BoardRungCarries::Every) {
                let row = nros_zephyr_build::knob_row(&env).unwrap();
                let want = if image_knob && env == "NROS_ENTITY_MAX_SUBSCRIBERS" {
                    "3".to_string()
                } else {
                    value
                };
                let sym = row.kconfig.strip_prefix("CONFIG_").unwrap();
                assert_eq!(
                    kconfig_default(&text, sym).as_deref(),
                    Some(want.as_str()),
                    "{sym} on the Zephyr road:\n{text}"
                );
            }

            let env_file = out.join("image-env.toml");
            run(LeafSystemArgs {
                image_env_out: Some(env_file.clone()),
                ..args(td.path())
            })
            .expect("the cmake road renders");
            let doc: toml::Table = std::fs::read_to_string(&env_file).unwrap().parse().unwrap();
            let rows = doc["env"].as_table().unwrap();
            for (env, value) in board_rung_tests::expected(BoardRungCarries::BoardOnly) {
                let want = if image_knob
                    && (env == "NROS_ENTITY_MAX_SUBSCRIBERS" || env == "NROS_ZENOH_MAX_SUBSCRIBERS")
                {
                    "3".to_string()
                } else {
                    value
                };
                assert_eq!(
                    rows.get(&env).and_then(|v| v.as_str()),
                    Some(want.as_str()),
                    "{env} on the cmake road: {rows:?}"
                );
            }
        }
    }

    /// #6563 -- the API row is the ENTRY's language. In the sibling form the
    /// entry is another package than the one holding `system.toml`, and PATH
    /// may hold a `Cargo.toml` (a self-pkg's component) beside a C or C++
    /// entry: `--entry-dir` names the entry, and its build file decides.
    #[test]
    fn the_api_row_is_the_entrys_language_not_the_system_dirs() {
        use crate::cmd::leaf_settings::board_rung_tests;
        let td = leaf_dir(&format!(
            "[image.t]\nboard = \"{}\"\nrmw = \"zenoh\"\n",
            board_rung_tests::BOARD
        ));
        std::fs::write(
            td.path().join("Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        )
        .unwrap();
        let entry = tempfile::tempdir().unwrap();
        std::fs::write(entry.path().join("CMakeLists.txt"), "project(caller C)\n").unwrap();
        let api = |entry_dir: Option<&std::path::Path>| {
            let frag = td.path().join("out").join("frag.conf");
            run(LeafSystemArgs {
                kconfig_out: Some(frag.clone()),
                language: None,
                entry_dir: entry_dir.map(std::path::Path::to_path_buf),
                ..args(td.path())
            })
            .expect("the Zephyr road renders");
            let text = std::fs::read_to_string(&frag).unwrap();
            ["NROS_RUST_API", "NROS_C_API", "NROS_CPP_API"]
                .into_iter()
                .filter(|s| text.lines().any(|l| l == format!("CONFIG_{s}=y")))
                .collect::<Vec<_>>()
        };
        assert_eq!(api(None), ["NROS_RUST_API"], "PATH's own `Cargo.toml`");
        assert_eq!(
            api(Some(entry.path())),
            ["NROS_CPP_API"],
            "the named entry is a CMake package: the TYPED carrier, C++"
        );
    }

    fn leaf_dir(system: &str) -> tempfile::TempDir {
        let td = tempfile::tempdir().unwrap();
        std::fs::write(td.path().join("CMakeLists.txt"), "project(x C)\n").unwrap();
        std::fs::write(td.path().join("system.toml"), system).unwrap();
        td
    }

    #[test]
    fn a_cmake_leaf_prints_every_key_from_its_system_toml() {
        let td = leaf_dir(
            "[system]\nname = \"c_talker\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             locator = \"tcp/192.0.3.1:7447\"\n\n\
             [image.freertos]\nboard = \"mps2-an385-freertos\"\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let rows: std::collections::BTreeMap<_, _> = rows(&leaf, "freertos", None, None, None)
            .into_iter()
            .collect();
        assert_eq!(
            rows["NROS_LEAF_SETTINGS"], "",
            "no settings road for a C leaf"
        );
        assert_eq!(rows["NROS_LEAF_BOARD"], "mps2-an385-freertos");
        assert_eq!(rows["NROS_LEAF_DEPLOY"], "freertos");
        assert_eq!(rows["NROS_LEAF_RMW"], "zenoh");
        assert_eq!(rows["NROS_LEAF_DOMAIN_ID"], "0");
        assert_eq!(rows["NROS_LEAF_LOCATOR"], "tcp/192.0.3.1:7447");
        // No fallback row: the manifest fallback it reported is deleted
        // (phase-445 W5), so it could only ever print `0`.
        assert!(!rows.contains_key("NROS_LEAF_FALLBACK"));
        // Absent keys are printed empty, never omitted.
        assert_eq!(rows["NROS_LEAF_IMAGE_NET"], "");
        assert_eq!(rows["NROS_LEAF_IMAGE_ENV"], "", "nothing asked for");
        assert_eq!(rows["NROS_LEAF_ROS_EDITION"], "", "no edition stated");
    }

    /// Issue 2087 -- the declared ROS edition reaches the cmake road, with the
    /// image's own row over `[system]`, like the RMW.
    #[test]
    fn the_declared_ros_edition_is_printed_per_image() {
        let td = leaf_dir(
            "[system]\nname = \"c_talker\"\nrmw = \"zenoh\"\nros_edition = \"jazzy\"\n\
             default_images = [\"a\"]\n\n\
             [image.a]\nboard = \"mps2-an385-freertos\"\n\n\
             [image.b]\nboard = \"mps2-an385-freertos\"\nros_edition = \"humble\"\n",
        );
        for (image, want) in [("a", "jazzy"), ("b", "humble")] {
            let leaf = leaf_system::read_image(td.path(), image).unwrap().unwrap();
            let rows: std::collections::BTreeMap<_, _> = rows(&leaf, "freertos", None, None, None)
                .into_iter()
                .collect();
            assert_eq!(rows["NROS_LEAF_ROS_EDITION"], want, "image {image}");
        }
    }

    /// Issue 2096 -- an image whose wiring reaches a CAN or ISO-TP endpoint
    /// builds zenoh-pico's link for it: from its locator, or from its RMW
    /// file's endpoints when the locator says nothing; an IP image implies
    /// neither, and the image's own `env` row outranks the implication.
    #[test]
    fn a_can_or_isotp_endpoint_implies_its_zenoh_pico_link() {
        let base = "[system]\nname = \"c\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.linux]\nboard = \"linux\"\n";
        let layers = |body: &str, rmw_file: Option<&str>| {
            let td = leaf_dir(&format!("{base}{body}"));
            if let Some(f) = rmw_file {
                std::fs::create_dir_all(td.path().join("rmw")).unwrap();
                std::fs::write(td.path().join("rmw/zenoh.json5"), f).unwrap();
            }
            let leaf = leaf_system::read(td.path()).unwrap().unwrap();
            crate::cmd::leaf_settings::image_layers(&leaf, None).unwrap()
        };

        let isotp = layers("locator = \"isotp/vcan0#tx_id=0x200;rx_id=0x201\"\n", None);
        assert_eq!(isotp["NROS_LINK_ISOTP"], "1", "the locator's link");
        assert!(!isotp.contains_key("NROS_LINK_CAN"));

        let file = layers(
            "",
            Some("{ mode: 'peer', listen: { endpoints: ['can/can0#id=0x100'] } }"),
        );
        assert_eq!(file["NROS_LINK_CAN"], "1", "an RMW-file endpoint's link");

        let ip = layers("locator = \"tcp/10.0.2.2:7447\"\n", None);
        assert!(!ip.contains_key("NROS_LINK_CAN") && !ip.contains_key("NROS_LINK_ISOTP"));

        let off = layers(
            "locator = \"isotp/vcan0#tx_id=0x200;rx_id=0x201\"\nenv = { NROS_LINK_ISOTP = \"0\" }\n",
            None,
        );
        assert_eq!(
            off["NROS_LINK_ISOTP"], "0",
            "the image outranks its implication"
        );
    }

    /// Issue 1712 -- a C leaf's `[image.<id>] env` becomes a cargo config the
    /// cmake road passes as `--config`; transport implications come first and
    /// the image's own statement outranks them (since phase-581 W9 `link.ip`
    /// is a registry row, stated under `[knobs.link]`, not as an env row);
    /// values are TOML-escaped.
    #[test]
    fn image_env_is_written_as_an_unforced_env_table() {
        let td = leaf_dir(
            "[system]\nname = \"c\"\nrmw = \"zenoh\"\n\n\
             [image.linux]\nboard = \"linux\"\nlocator = \"serial/ttyUSB0\"\n\
             env = { Q = \"a\\\"b\" }\n\
             knobs = { log = { max_level = \"warn\" }, link = { ip = 1 } }\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let layers = crate::cmd::leaf_settings::image_layers(&leaf, None).unwrap();
        assert_eq!(
            layers["NROS_ZENOH_NO_SMOLTCP"], "1",
            "the serial implication"
        );
        assert_eq!(
            layers["NROS_LINK_IP"], "1",
            "the image outranks its implication"
        );
        let out = td.path().join("b/nros-image-env.toml");
        assert_eq!(
            write_image_env(&out, &layers, &Default::default(), None)
                .unwrap()
                .as_deref(),
            Some(out.as_path())
        );
        let text = std::fs::read_to_string(&out).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        let env = doc["env"].as_table().unwrap();
        // Issue 2951 -- the level name `warn` is carried as its index.
        assert_eq!(env["NROS_LOG_MAX_LEVEL"].as_str(), Some("3"));
        assert_eq!(env["Q"].as_str(), Some("a\"b"));
        assert!(
            env.values().all(toml::Value::is_str),
            "a `{{ value, force }}` table would outrank the shell: {text}"
        );
        // Unchanged content leaves the file alone; an image that states
        // nothing removes it.
        let before = std::fs::metadata(&out).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_image_env(&out, &layers, &Default::default(), None).unwrap();
        assert_eq!(std::fs::metadata(&out).unwrap().modified().unwrap(), before);
        assert_eq!(
            write_image_env(&out, &Default::default(), &Default::default(), None).unwrap(),
            None
        );
        assert!(!out.exists());
    }

    /// phase-484 W8 -- an `[image.<id>] env` row keyed by a RETIRED knob
    /// spelling is refused naming the canonical one, not carried.
    #[test]
    fn a_retired_image_env_key_is_refused() {
        let td = leaf_dir(
            "[system]\nname = \"c\"\nrmw = \"zenoh\"\n\n\
             [image.linux]\nboard = \"linux\"\n\
             env = { ZPICO_MAX_QUERYABLES = \"4\" }\n", // retired spelling: the refusal case
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let err = crate::cmd::leaf_settings::image_layers(&leaf, None)
            .expect_err("a retired key must refuse")
            .to_string();
        assert!(
            err.contains("set NROS_ZENOH_MAX_QUERYABLES instead"),
            "{err}"
        );
        // The canonical env spelling is refused too, naming the knob's one
        // spelling (phase-484 W8: release 0.6.0 warned), and that spelling
        // is carried.
        let td = leaf_dir(
            "[system]\nname = \"c\"\nrmw = \"zenoh\"\n\n\
             [image.linux]\nboard = \"linux\"\n\
             env = { NROS_ZENOH_MAX_QUERYABLES = \"4\" }\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let err = crate::cmd::leaf_settings::image_layers(&leaf, None)
            .expect_err("an env row naming a registry knob must refuse")
            .to_string();
        assert!(
            err.contains("[image.linux.knobs.entity] max_queryables"),
            "{err}"
        );
        let td = leaf_dir(
            "[system]\nname = \"c\"\nrmw = \"zenoh\"\n\n\
             [image.linux]\nboard = \"linux\"\n\
             knobs = { entity = { max_queryables = 4 } }\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let layers = crate::cmd::leaf_settings::image_layers(&leaf, None).unwrap();
        assert_eq!(layers["NROS_ENTITY_MAX_QUERYABLES"], "4");
        // phase-581 W7 -- carried to the zenoh pool it sizes.
        assert_eq!(layers["NROS_ZENOH_MAX_QUERYABLES"], "4");
    }

    /// phase-481 W3 -- a leaf's `conf` resolves beside its `system.toml`; a
    /// missing fragment is refused naming the row; a bringup answers nothing
    /// (`nros build` owns that road's overlays).
    #[test]
    fn a_leaf_conf_resolves_beside_its_system_toml() {
        let td = leaf_dir(
            "[system]\nname = \"t\"\n\n[image.zephyr_xrce]\nboard = \"zephyr\"\n\
             rmw = \"xrce\"\nconf = [\"prj-xrce.conf\"]\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let e = leaf_conf_paths(&leaf).unwrap_err();
        assert!(
            e.contains("[image.zephyr_xrce] conf") && e.contains("prj-xrce.conf"),
            "{e}"
        );
        std::fs::write(td.path().join("prj-xrce.conf"), "CONFIG_NET_TCP=y\n").unwrap();
        let got = leaf_conf_paths(&leaf).unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].is_absolute() || got[0].starts_with(td.path()));
        assert!(got[0].ends_with("prj-xrce.conf"));

        let bringup = tempfile::tempdir().unwrap();
        std::fs::write(
            bringup.path().join("system.toml"),
            "[image.z]\nboard = \"zephyr\"\nconf = [\"prj-zenoh.conf\"]\n",
        )
        .unwrap();
        let b = leaf_system::read_image(bringup.path(), "z")
            .unwrap()
            .unwrap();
        assert!(
            leaf_conf_paths(&b).unwrap().is_empty(),
            "nros build owns a bringup's conf"
        );
    }

    /// The deploy token comes from the board catalog, so the in-tree boards
    /// map to the platform module axis the C/C++ leaves have always named.
    /// Issue 1782 -- a leaf naming a Zephyr board PACKAGE gets that package's
    /// own Kconfig; the generic `zephyr` board carries none; a bringup and an
    /// application that calls `nano_ros_use_board()` itself get nothing added.
    #[test]
    fn a_zephyr_leaf_gets_its_board_packages_conf() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root).expect("in-tree board catalog");
        let td = leaf_dir(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n\
             [image.zephyr]\nboard = \"mps2-an385-zephyr\"\n",
        );
        let leaf = leaf_system::read(td.path()).unwrap().unwrap();
        let got = board_conf_paths(&leaf, Some(&catalog), Some(&root), "mps2-an385-zephyr");
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].ends_with("nros-board-mps2-an385-zephyr/prj.conf"),
            "{got:?}"
        );
        let text = std::fs::read_to_string(&got[0]).unwrap();
        assert!(
            text.contains("CONFIG_TEST_RANDOM_GENERATOR=y"),
            "the board's tail"
        );

        assert!(
            board_overlay_paths(&leaf, Some(&catalog), Some(&root), "mps2-an385-zephyr").is_empty(),
            "mps2-an385-zephyr carries no overlay"
        );
        // phase-524 W3 -- a board package's overlay reaches the leaf too.
        let ovl = board_overlay_paths(&leaf, Some(&catalog), Some(&root), "nucleo-f767zi-zephyr");
        assert_eq!(ovl.len(), 1, "{ovl:?}");
        assert!(
            ovl[0].ends_with("nros-board-nucleo-f767zi-zephyr/boards/nucleo_f767zi.overlay"),
            "{ovl:?}"
        );
        // A HWMv2 west board with qualifiers (`rpi_pico/rp2040/w`) names its
        // overlay by the flattened id.
        let ovl = board_overlay_paths(&leaf, Some(&catalog), Some(&root), "rpi-pico-w-zephyr");
        assert_eq!(ovl.len(), 1, "{ovl:?}");
        assert!(
            ovl[0].ends_with("nros-board-rpi-pico-w-zephyr/boards/rpi_pico_rp2040_w.overlay"),
            "{ovl:?}"
        );

        assert!(
            board_conf_paths(&leaf, Some(&catalog), Some(&root), "zephyr").is_empty(),
            "the generic board package carries no Kconfig"
        );
        assert!(
            board_conf_paths(&leaf, Some(&catalog), Some(&root), "mps2-an385-freertos").is_empty(),
            "a board with no [board.zephyr] block answers nothing"
        );

        std::fs::write(
            td.path().join("CMakeLists.txt"),
            "nano_ros_use_board(mps2-an385-zephyr)\nfind_package(Zephyr)\n",
        )
        .unwrap();
        assert!(
            board_conf_paths(&leaf, Some(&catalog), Some(&root), "mps2-an385-zephyr").is_empty(),
            "nano_ros_use_board() already merges them"
        );
        assert!(
            board_overlay_paths(&leaf, Some(&catalog), Some(&root), "nucleo-f767zi-zephyr")
                .is_empty(),
            "nano_ros_use_board() already appends the overlay"
        );

        let bringup = tempfile::tempdir().unwrap();
        std::fs::write(
            bringup.path().join("system.toml"),
            "[image.z]\nboard = \"mps2-an385-zephyr\"\n",
        )
        .unwrap();
        let b = leaf_system::read_image(bringup.path(), "z")
            .unwrap()
            .unwrap();
        assert!(
            board_conf_paths(&b, Some(&catalog), Some(&root), "mps2-an385-zephyr").is_empty(),
            "nros build owns a bringup's board files"
        );
    }

    /// Issue 2290 -- a Zephyr board whose default link is IP (it carries `tcp`
    /// or `udp` and states no `[board.net] host_serial`) turns the network
    /// stack on in its OWN files. A scaffolded workspace image names no
    /// `os_config` fragment, so the board package's conf and the snippets the
    /// board names are all it gets: without `CONFIG_NETWORKING` there, native_sim
    /// failed to link (Zephyr had no random source) and mps2-an385 booted into
    /// `ConnectionFailed`. `qemu-cortex-a53` kept its network in the one
    /// bringup that used it until its board package took it over.
    #[test]
    fn a_zephyr_board_whose_default_link_is_ip_states_a_network_stack() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root).expect("in-tree board catalog");
        let mut checked = Vec::new();
        let mut wrong = Vec::new();
        for d in catalog.descriptors() {
            let Some(z) = &d.zephyr else { continue };
            let name = d.names[0].as_str();
            let net = crate::cmd::build::descriptor_board_net(d, name, Some(&root)).unwrap();
            let ip = net.links.iter().any(|l| l == "tcp" || l == "udp");
            if !ip || net.host_serial.is_some() {
                continue;
            }
            let td = leaf_dir(&format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.z]\nboard = \"{name}\"\n"
            ));
            let leaf = leaf_system::read(td.path()).unwrap().unwrap();
            let mut confs = board_conf_paths(&leaf, Some(&catalog), Some(&root), name);
            for s in &z.snippets {
                let dir = root.join("zephyr/snippets").join(s);
                confs.extend(
                    std::fs::read_dir(&dir)
                        .unwrap_or_else(|e| panic!("{name}: snippet {}: {e}", dir.display()))
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "conf")),
                );
            }
            let states = confs.iter().any(|p| {
                std::fs::read_to_string(p)
                    .unwrap_or_default()
                    .lines()
                    .any(|l| l.trim() == "CONFIG_NETWORKING=y")
            });
            checked.push(name.to_string());
            if !states {
                wrong.push(format!(
                    "{name}: states no CONFIG_NETWORKING=y in its board conf or snippets \
                     (files: {confs:?})"
                ));
            }
        }
        for b in ["zephyr", "mps2-an385-zephyr", "qemu-cortex-a53"] {
            assert!(
                checked.iter().any(|c| c == b),
                "{b} not checked: {checked:?}"
            );
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Issue 2290 -- the other half: a Zephyr board whose OWN conf turns the
    /// IP stack off (`CONFIG_NETWORKING=n`) has a serial link as its default,
    /// so it states the host-side port in `[board.net] host_serial`. Without
    /// it `nros new <ws> --board <b>` wrote no locator, and the image dialled
    /// the TCP Kconfig default with no stack (`nucleo-f767zi-zephyr`).
    #[test]
    fn a_zephyr_board_whose_conf_turns_ip_off_states_its_host_serial() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root).expect("in-tree board catalog");
        let mut checked = Vec::new();
        let mut wrong = Vec::new();
        for d in catalog.descriptors() {
            if d.zephyr.is_none() {
                continue;
            }
            let name = d.names[0].as_str();
            let td = leaf_dir(&format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.z]\nboard = \"{name}\"\n"
            ));
            let leaf = leaf_system::read(td.path()).unwrap().unwrap();
            let confs = board_conf_paths(&leaf, Some(&catalog), Some(&root), name);
            let ip_off = confs.iter().any(|p| {
                std::fs::read_to_string(p)
                    .unwrap_or_default()
                    .lines()
                    .any(|l| l.trim() == "CONFIG_NETWORKING=n")
            });
            if !ip_off {
                continue;
            }
            checked.push(name.to_string());
            let net = crate::cmd::build::descriptor_board_net(d, name, Some(&root)).unwrap();
            if !net.links.iter().any(|l| l == "serial") || net.host_serial.is_none() {
                wrong.push(format!(
                    "{name}: its conf turns NETWORKING off, but its [board.net] carries \
                     links {:?} and host_serial {:?}",
                    net.links, net.host_serial
                ));
            }
        }
        assert!(
            checked.iter().any(|c| c == "nucleo-f767zi-zephyr"),
            "nucleo-f767zi-zephyr not checked: {checked:?}"
        );
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Issue 2200 -- the in-tree pair `check cmake-cli-rows` reads: the
    /// `mps2-an385-zephyr` board package carries a `prj.conf` AND the
    /// `cpp-port-minimal-publisher/zephyr` leaf names an `os_config` fragment,
    /// so a two-item `;`-joined list of both is the shape that lost a conf
    /// file. (They print as two rows now, `NROS_LEAF_BOARD_CONF` and
    /// `NROS_LEAF_CONF`; the gate still reads a two-item list.) If
    /// either side stops carrying its file, that gate stops exercising the
    /// shape that lost a conf file, and this says so.
    #[test]
    fn the_in_tree_board_plus_leaf_conf_row_has_two_items() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root).expect("in-tree board catalog");
        let dir = root.join("examples/templates/cpp-port-minimal-publisher/zephyr");
        let leaf = leaf_system::read(&dir)
            .unwrap()
            .expect("a leaf system.toml");
        let board = leaf.board.clone().expect("the leaf names a board");
        let mut conf = board_conf_paths(&leaf, Some(&catalog), Some(&root), &board);
        conf.extend(leaf_conf_paths(&leaf).unwrap());
        let conf: Vec<String> = conf.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(conf.len(), 2, "{conf:?}");
        assert!(
            conf[0].ends_with("nros-board-mps2-an385-zephyr/prj.conf"),
            "{conf:?}"
        );
        assert!(conf[1].ends_with("prj-zenoh.conf"), "{conf:?}");
        let row = cmake_list_row("NROS_LEAF_CONF", &conf).unwrap();
        assert_eq!(row, conf.join(";"));
    }

    /// Issue 2200 -- an item a cmake list cannot carry whole is refused,
    /// naming the row and the item; a balanced bracket pair is not.
    #[test]
    fn a_list_row_refuses_items_a_cmake_list_cannot_carry() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(cmake_list_row("R", &s(&[])).unwrap(), "");
        assert_eq!(
            cmake_list_row("R", &s(&["/a/b.conf", "/c/[d]/e.conf"])).unwrap(),
            "/a/b.conf;/c/[d]/e.conf"
        );
        for bad in [
            "/a;b.conf",
            "/a\nb.conf",
            "/a\rb.conf",
            "/a[b.conf",
            "/a]b.conf",
        ] {
            let e = cmake_list_row("NROS_LEAF_CONF", &s(&["/ok.conf", bad])).unwrap_err();
            assert!(
                e.contains("NROS_LEAF_CONF") && e.contains("rename it"),
                "{e}"
            );
        }
    }

    #[test]
    fn the_deploy_token_is_the_boards_platform() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root).expect("in-tree board catalog");
        assert_eq!(deploy_token(Some(&catalog), "native"), "native");
        assert_eq!(
            deploy_token(Some(&catalog), "mps2-an385-freertos"),
            "freertos"
        );
        // Both ThreadX boards are one platform FAMILY on the C/C++ axis — the
        // tuple spelled them `deploy="threadx"` with the board beside it.
        assert_eq!(deploy_token(Some(&catalog), "threadx-linux"), "threadx");
        assert_eq!(deploy_token(Some(&catalog), "rv-virt-threadx"), "threadx");
        assert_eq!(deploy_token(Some(&catalog), "qemu-armv7a-nuttx"), "nuttx");
        assert_eq!(deploy_token(Some(&catalog), "zephyr"), "zephyr");
        // No C/C++ platform module for esp32: passed through, not invented.
        assert_eq!(
            deploy_token(Some(&catalog), "esp32-c3-baremetal"),
            "esp32-c3-baremetal"
        );
        assert_eq!(
            deploy_token(Some(&catalog), "no-such-board"),
            "no-such-board"
        );
        assert_eq!(deploy_token(None, "freertos"), "freertos");
    }
}
