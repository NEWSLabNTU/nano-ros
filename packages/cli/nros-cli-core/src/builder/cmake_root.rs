//! Stage 4b — emit the cmake workspace root (phase-383 W4, RFC-0065 D3).
//!
//! ## What this replaces
//!
//! `examples/workspaces/c/CMakeLists.txt` — ~70 lines doing four jobs, none of
//! them user intent:
//!
//! 1. map the board to a `CMAKE_TOOLCHAIN_FILE`, **before `project()`**,
//!    because that is the first compiler probe;
//! 2. list the packages by hand;
//! 3. filter which entries belong to the active platform, by hand;
//! 4. promote `NUTTX_DIR` out of a cmake directory scope.
//!
//! All four are derivable. There are nine such roots in-tree and each can drift
//! independently; a workspace that gains a package but forgets the `SUBDIRS`
//! line simply does not build it, silently, because an absent subdir is not an
//! error.
//!
//! ## This root lives under `build/`
//!
//! Like everything stage 4 writes (RFC-0098 D1/D9 — a workspace has no root
//! build file; the cargo side's entry is its own root, see
//! [`super::cargo_config`]). CMake has no root/member rule to get in the way:
//! `add_subdirectory` takes an arbitrary source dir, so the generated root sits at
//! `build/<coord>/CMakeLists.txt` where RFC-0065 D8 wants it, and switching
//! board or RMW selects a different coordinate instead of thrashing one tree.
//!
//! One consequence worth stating: `add_subdirectory(<src> <bin>)` needs the
//! second argument when the source is outside the tree, and every subdir here
//! is. That is why the emitted calls carry a binary dir.
//!
//! ## What it does NOT derive
//!
//! **The preamble** (W4.c). `autoware-safety-island`'s root calls
//! `find_package(Eigen3 REQUIRED)`, which nothing in the tree implies. An
//! optional `<bringup>/cmake/preamble.cmake` is included before `project()` if
//! present.
//!
//! **Whether a package builds.** ASI adds `src/s32z2_board_glue` only when the
//! NXP SDK is provisioned — "the pkg's own CMakeLists gates and reports". The
//! emitter lists it; the package decides. A package that excludes itself is
//! normal, not an error (W4.d).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use nros_lang::Language;

use super::discover::Discovered;

/// The `nano_ros_add_executable(...)` call a generated root emits (W4.b).
///
/// A C/C++ entry package is that ONE call: `SOURCES` is optional when `LAUNCH`
/// is present, because the verb generates the TU that carries `main`. So unlike
/// the Rust side there is no package to write — no `CMakeLists.txt`, no
/// `main.c`, no `package.xml`, which is exactly what W4.b says ("deletes the
/// package and emits its one call").
///
/// `BOARD` and `DEPLOY` come from the resolved image rather than being written
/// as literals, which is what closes issue 0798: a generated entry cannot
/// disagree with the board it was generated for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmakeEntry {
    /// Target name — `<image>_entry`, the same derivation the Rust side uses.
    pub name: String,
    /// `IMAGE` — the image id, so a fact several images of one configure may
    /// state differently (its RMW file, RFC-0109 D6) is asked per entry.
    pub image: String,
    /// `LAUNCH` — a launch file name, or `default` for the bringup's own.
    pub launch: String,
    /// `LAUNCH_ARGS k=v` — how an image selects a machine.
    pub args: Vec<(String, String)>,
    /// `LANG` — from the workspace's own packages. phase-469: the enum; the
    /// cmake token is rendered by [`Language::as_str`] at the one emit site
    /// below, so the property's spelling has a single producer.
    pub lang: Language,
    /// `DEPLOY` — the board token the macro resolves against.
    pub deploy: String,
    /// `PANIC` — RFC-0077 policy, when the image declares one.
    pub panic: Option<String>,
    /// `DOMAIN_ID` — the image's resolved domain (`[image.<id>]`, else its
    /// defaults, else `[system]`; `leaf_system`'s one resolver). Issue 1946: it
    /// is PER ENTRY because several images share one configure, so a
    /// configure-wide `-DNROS_DOMAIN_ID` cannot carry it.
    pub domain_id: Option<u32>,
    /// `LOCATOR` — the image's resolved connect locator (`[image.<id>]`, its
    /// defaults, then `[system]`). Phase-535 W3: PER ENTRY for the reason
    /// `domain_id` is — the pair images of one bringup share a configure and
    /// dial different routers, so a configure-wide `-DNROS_ENTRY_LOCATOR`
    /// cannot carry it.
    pub locator: Option<String>,
    /// `IMAGE_NET` — the image's resolved network (`NROS_IMAGE_NET` text,
    /// RFC-0103 D10f). Per entry for the same reason: the two images of a
    /// pair state different addresses, and identical ones seed identical
    /// zenoh ids.
    pub image_net: Option<String>,
}

/// RFC-0071 D19 — the deployment identity the OWNED entries of one configure
/// state: the image's resolved locator and domain (`leaf_system`'s one
/// resolver, the same one a generated entry's `LOCATOR` / `DOMAIN_ID` come
/// from).
///
/// A generated entry carries these per call. An owned entry is a SUBDIR whose
/// own `CMakeLists.txt` builds the image, so nothing carried them: the RTOS
/// typed carrier (`nros_components_register_node(... TYPED DEPLOY <rtos>)`)
/// baked its platform default (`tcp/10.0.2.2:7447`) instead of the image's
/// router. The leaf road read them from the leaf's `system.toml` and applied
/// them with `nros_apply_leaf_identity()`; the root applies them with the SAME
/// macro, in the directory scope every subdirectory inherits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnedIdentity {
    /// `NROS_DEPLOY` — the image's board, verbatim, as a generated entry's
    /// `DEPLOY` says it. Without it an owned entry's `nano_ros_add_executable`
    /// takes the HOST deploy, so on an embedded board the locator and domain
    /// bake stays inactive (issue 2433, measured on threadx-linux).
    pub deploy: Option<String>,
    /// `NROS_ENTRY_LOCATOR`, when the image states one.
    pub locator: Option<String>,
    /// `NROS_DOMAIN_ID`, when the image resolves one.
    pub domain_id: Option<u32>,
    /// `NROS_LEAF_IMAGE_ID` — the image board facts are asked for (issue
    /// 2750). `board-facts --deploy` matches the bringup's `[image.*]` KEYS,
    /// and `NROS_DEPLOY` is the board: an image not named after its board was
    /// refused. Set by [`Self::agree`] to the first owned image; the owned
    /// images of one configure share its board, so any of them answers the
    /// same facts. Not part of the agreement.
    pub image: Option<String>,
}

impl OwnedIdentity {
    /// The ONE identity the owned images of a configure share, from each
    /// image's `(id, identity)`. A configure is one directory scope, so two
    /// owned images stating different values cannot both be carried: that is
    /// refused, naming both, rather than one silently dialling the other's
    /// router. `None` when no owned image states anything.
    pub fn agree(images: &[(String, OwnedIdentity)]) -> Result<Option<OwnedIdentity>, String> {
        let mut it = images.iter();
        let Some((first_id, first)) = it.next() else {
            return Ok(None);
        };
        let same = |a: &OwnedIdentity, b: &OwnedIdentity| {
            (&a.deploy, &a.locator, a.domain_id) == (&b.deploy, &b.locator, b.domain_id)
        };
        for (id, other) in it {
            // Issue 2750 -- the configure's board facts are asked for its FIRST
            // owned image, which is right only because every owned image of
            // one configure names the same board. Asserted, never assumed: two
            // boards would build the second image on the first one's facts.
            if other.deploy != first.deploy {
                return Err(format!(
                    "the owned entries of one configure name different boards: image \
                     `{first_id}` is for `{}`, image `{id}` is for `{}`. A configure builds \
                     for one board; give each board its own bringup",
                    first.deploy.as_deref().unwrap_or("<none>"),
                    other.deploy.as_deref().unwrap_or("<none>"),
                ));
            }
            if !same(other, first) {
                return Err(format!(
                    // History: RFC-0071 D19.
                    "the owned entries of one configure state different identities: \
                     image `{first_id}` {first:?}, image `{id}` {other:?}. A configure \
                     is one directory scope, so its owned entries share one locator and \
                     domain; give each its own bringup, or state the same"
                ));
            }
        }
        Ok(
            (first.deploy.is_some() || first.locator.is_some() || first.domain_id.is_some()).then(
                || OwnedIdentity {
                    image: Some(first_id.clone()),
                    ..first.clone()
                },
            ),
        )
    }
}

/// Everything the emitted root needs that is not in [`Discovered`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmakeRootSpec {
    /// Workspace root, so subdir paths can be made relative to the manifest.
    pub workspace: PathBuf,
    /// The configure's `--base-paths` (issue 3141): which source roots the
    /// workspace's interface search path names.
    pub base_paths: Vec<PathBuf>,
    /// Bringup package name — `nano_ros_workspace(SYSTEM …)`.
    pub system: String,
    /// The bringup's directory, as the planner found it under the package
    /// roots (issue 3121: never `<workspace>/src/<system>` by hand). Read only
    /// for [`Self::entries`]' `BRINGUP`.
    pub bringup_dir: PathBuf,
    /// Whether the bringup has a model to plan. `false` for a configure whose
    /// images all build OWNED entries and whose bringup has no launch file
    /// (RFC-0071 D19): the root still names SYSTEM, whose `[system] features`
    /// are the runtime's capability axes, and adds `NO_PLAN`.
    pub plan: bool,
    /// nano-ros platform token (`posix`, `freertos`, `nuttx`, …).
    pub platform: String,
    /// nano-ros board id, or `None` for a host build that names none.
    pub board: Option<String>,
    /// RMW backend.
    pub rmw: String,
    /// Repo-relative toolchain file from the board descriptor's `[board.cmake]`,
    /// or `None` for a host board that needs none.
    pub toolchain_file: Option<String>,
    /// RFC-0144 D2 -- the device loader of an image linked dynamically, from
    /// the board's `[board.linux]`; `None` for a static image. The board's
    /// toolchain file reads it, so the loader is never spelled there.
    pub dynamic_loader: Option<String>,
    /// nano-ros checkout, for resolving the toolchain file.
    pub nano_ros_root: PathBuf,
    /// Package dirs to omit — west/idf entries, and entries for other boards.
    pub excluded: BTreeSet<PathBuf>,
    /// The entries this root must EMIT (W4.b).
    ///
    /// EVERY image that lands on this coordinate, not just the one being built:
    /// they share `build/<coord>/`, so a root carrying one image's entry is
    /// rewritten by the next image's build and the workspace never has more
    /// than one executable declared at a time. Same defect the cargo root had
    /// (its member list changed per image, which made `Cargo.lock` churn), and
    /// the same answer — the root is a property of the WORKSPACE.
    ///
    /// An image whose hand-written package still exists contributes nothing: it
    /// is a discovered SUBDIR and a second target of that name would collide.
    /// That is what makes D13's migration incremental.
    pub entries: Vec<CmakeEntry>,
    /// RFC-0071 D19 — the identity this configure's OWNED entries state
    /// ([`OwnedIdentity::agree`]), applied before the subdirectories are
    /// added; `None` when it has none or states nothing.
    pub owned_identity: Option<OwnedIdentity>,
    /// phase-481 W4 — whether [`IMAGE_ENV_FILE`] sits beside the root: the
    /// images on this configure state `[image.<id>] env` (they all resolve the
    /// same rows; the coordinate is keyed on them).
    pub image_env: bool,
    // Issue 2841.
    /// This configure exists for its images' own CONFIGURATION
    /// (its coordinate carries `-cfg<hash>`), so its runtime is theirs. The
    /// root then sets `NROS_CONFIGURE_BUILDS_IMAGES_ONLY`, and a component's
    /// own native executable is not built here: it is not one of the images,
    /// and an image-only link requirement (a board hook) would break it. The
    /// configure with the default runtime builds those.
    pub images_only: bool,
    /// Issue 2433 -- on a CROSS board, the image sized by the census of its
    /// owned entry: nothing else on this road sizes a program with no model.
    pub owned_census: Option<OwnedCensus>,
    /// Issue 3077 -- every owned entry's package directory (relative to the
    /// workspace root) that this configure's images build. An owned entry no
    /// sizing arm above covers gets its stale descriptor retired: its
    /// producers are the only writers, so with none reached the file from an
    /// earlier shape would outlive the configure (RFC-0100: a stale descriptor
    /// is deleted whichever shape wrote it).
    pub owned_entries: Vec<String>,
    /// The Rust node packages this root registers by derivation, from the
    /// bringup's `[[component]]` rows (`nano_ros_workspace(CARGO_NODES …)`):
    /// cargo crates with no `CMakeLists.txt`, so not subdirs
    /// ([`super::cargo_node::derived_registrations`]).
    pub cargo_nodes: Vec<super::cargo_node::CargoNodeRegistration>,
}

/// Issue 2433 -- which image's census sizes the owned entry, and where the
/// two packages are. Workspace-relative, like every other path in the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedCensus {
    /// The bringup's directory, relative to the workspace root
    /// (`src/<bringup>`, or deeper: issue 2862).
    pub bringup: String,
    /// The bringup's name (its package's), which keys its census.
    pub name: String,
    /// The image id the census is taken for.
    pub image: String,
    /// The owned package's directory, relative to the workspace root.
    pub package: String,
    /// Issue 2904 -- a HOST image (posix) is the census's producer and is not
    /// sized by one, so it gets only what its bringup declares (the service
    /// families its nodes serve, and `[lifecycle] managed_nodes`): the
    /// descriptor from the bringup's declaration, with no census taken.
    pub declared_only: bool,
}

/// phase-481 W4 — the image-env cargo config `nros build` writes beside a
/// workspace cmake root, and the root records as the configure's
/// `NROS_IMAGE_ENV_CONFIG` (issue 1712's carrier, `NanoRosImageEnv.cmake`).
pub const IMAGE_ENV_FILE: &str = "nros-image-env.toml";

/// The first line of every root [`write`] emits. Issue 2343 reads it as the
/// mark of a generated root: a directory whose `CMakeLists.txt` does not open
/// with it was not written by `nros build`, and nothing removes it.
/// History: phase-383 W4. Roots written before issue 2443 carry that id in
/// this line; [`is_generated_header`] still recognises them.
pub const GENERATED_HEADER: &str = "# GENERATED by `nros build` — DO NOT EDIT.\n";

/// Whether `first_line` is a generated root's header: [`GENERATED_HEADER`],
/// or an older nros's spelling of it, which named an id between the two
/// halves (`# GENERATED by \`nros build\` (…) — DO NOT EDIT.`).
pub fn is_generated_header(first_line: &str) -> bool {
    let line = first_line.trim_end();
    line.starts_with("# GENERATED by `nros build`") && line.ends_with("— DO NOT EDIT.")
}

/// The names of the packages the generated root adds ([`is_subdir`]): the
/// packages whose registrations its configure composes, which is what stage
/// 3.5 composes the seed over (phase-530 W5,
/// `cmd::build::RegisteredScope::RootPackages`). One predicate with the root's
/// SUBDIRS, so a package cannot register into one and not the other.
pub fn root_subdir_names(
    discovered: &Discovered,
    excluded: &BTreeSet<PathBuf>,
) -> BTreeSet<String> {
    discovered
        .packages
        .iter()
        .filter(|p| is_subdir(p, excluded))
        .map(|p| p.name.clone())
        .collect()
}

/// Every package whose registration the root for the bringup at `bringup_dir`
/// composes, name to directory: its subdirs ([`root_subdir_names`]) and the Rust
/// node packages it registers by derivation ([`root_cargo_nodes`]). Stage 3.5
/// composes the seed over this set, so it must be the configure's own. A row
/// [`root_cargo_nodes`] refuses contributes nothing here: stage 4 writes the
/// root and reports the refusal.
pub fn root_registered_packages(
    discovered: &Discovered,
    excluded: &BTreeSet<PathBuf>,
    bringup_dir: &Path,
) -> std::collections::BTreeMap<String, PathBuf> {
    let mut out: std::collections::BTreeMap<String, PathBuf> = discovered
        .packages
        .iter()
        .filter(|p| is_subdir(p, excluded))
        .map(|p| (p.name.clone(), p.dir.clone()))
        .collect();
    for n in root_cargo_nodes(discovered, excluded, bringup_dir).unwrap_or_default() {
        out.insert(n.package, n.dir);
    }
    out
}

/// The generated entry's language for a root over `discovered`: C++ when a
/// package needs a C++ entry, or when the bringup registers Rust nodes by
/// derivation (`CARGO_NODES`). The `cpp` entry pack constructs Rust
/// components and the `c` pack does not, so a Rust component declared only by
/// its bringup's `[[component]]` row (no `[package.metadata.nros.node]`) needs
/// C++ as much as one that carries the marker. One rule for both stage-4 sites.
// #6204: the pure-Rust image on a `link_kind = "cmake"` board was handed the
// `c` pack and refused.
pub fn root_entry_lang(
    discovered: &Discovered,
    excluded: &BTreeSet<PathBuf>,
    bringup_dir: &Path,
) -> nros_lang::Language {
    let cpp_package = discovered
        .packages
        .iter()
        .any(|p| super::discover::needs_cpp_entry(&p.dir));
    let rust_nodes =
        root_cargo_nodes(discovered, excluded, bringup_dir).is_ok_and(|n| !n.is_empty());
    if cpp_package || rust_nodes {
        nros_lang::Language::Cpp
    } else {
        nros_lang::Language::C
    }
}

/// The Rust node packages a root for the bringup at `bringup_dir` registers by
/// derivation ([`CmakeRootSpec::cargo_nodes`]): the bringup's `[[component]]`
/// rows over the workspace packages the root does not leave out.
pub fn root_cargo_nodes(
    discovered: &Discovered,
    excluded: &BTreeSet<PathBuf>,
    bringup_dir: &Path,
) -> Result<Vec<super::cargo_node::CargoNodeRegistration>, String> {
    super::cargo_node::derived_registrations(
        bringup_dir,
        discovered
            .packages
            .iter()
            .filter(|p| !excluded.contains(&p.dir))
            .map(|p| (p.name.as_str(), p.dir.as_path())),
    )
}

/// Issue 2754 -- refuse a kept package that USES a workspace CMake package the
/// root leaves out, naming the `<depend>` to add.
///
/// A root adds its bringup's closure only (`cmd::build::bringup_closure_dirs`),
/// so a dependency a package uses but never declares in its `package.xml`
/// drops out. Building the whole workspace hid that. Without this check the
/// host configure fails on a missing package or target, naming neither the
/// package.xml nor the line.
///
/// A use is `find_package(<pkg>` or a `<pkg>::` target in the kept package's
/// own `CMakeLists.txt`, comments stripped. Interface packages are never
/// subdirectories (they resolve through `NROS_INTERFACE_SEARCH_PATH`), so
/// leaving one out changes nothing and none is named here.
///
/// # Errors
/// Every such use, one line each, with the fix.
pub fn refuse_undeclared_workspace_uses(
    discovered: &Discovered,
    kept: &BTreeSet<PathBuf>,
    bringup: &str,
) -> Result<(), String> {
    let left_out: Vec<&str> = discovered
        .packages
        .iter()
        .filter(|p| !kept.contains(&p.dir) && crate::routing::cmake_node(p))
        .map(|p| p.name.as_str())
        .collect();
    if left_out.is_empty() {
        return Ok(());
    }
    let mut found = Vec::new();
    for pkg in discovered.packages.iter().filter(|p| kept.contains(&p.dir)) {
        let file = pkg.dir.join("CMakeLists.txt");
        // #7190 — a package found through `--base-paths` sits outside the
        // project, where the stamp's digest does not reach: record the read.
        let Ok(text) = crate::configure_stamp::read_external(&file) else {
            continue;
        };
        let code: String = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        for other in &left_out {
            if *other == pkg.name {
                continue;
            }
            if uses_package(&code, other) {
                found.push(format!(
                    "  `{}` uses `{other}` ({}) but its package.xml does not depend on it; \
                     add `<depend>{other}</depend>` to {}",
                    pkg.name,
                    file.display(),
                    pkg.dir.join("package.xml").display()
                ));
            }
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the build for bringup `{bringup}` adds only the packages its images reach through \
         `<depend>`, and these packages use one it leaves out:\n{}",
        found.join("\n")
    ))
}

/// Whether CMake `code` (comments stripped) names package `name` as
/// `find_package(<name>` or as a `<name>::` target.
fn uses_package(code: &str, name: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let after_ok = |rest: &str| rest.chars().next().is_none_or(|c| !ident(c));
    let mut i = 0;
    while let Some(off) = code[i..].find("find_package(") {
        let rest = code[i + off + "find_package(".len()..].trim_start();
        if let Some(tail) = rest.strip_prefix(name)
            && after_ok(tail)
        {
            return true;
        }
        i += off + 1;
    }
    let target = format!("{name}::");
    let mut i = 0;
    while let Some(off) = code[i..].find(&target) {
        let at = i + off;
        if code[..at].chars().next_back().is_none_or(|c| !ident(c)) {
            return true;
        }
        i = at + 1;
    }
    false
}

/// Render the root `CMakeLists.txt` written to `manifest_dir`.
pub fn render(
    discovered: &Discovered,
    manifest_dir: &Path,
    spec: &CmakeRootSpec,
) -> Result<String, String> {
    // A cmake subdir must carry a CMakeLists. A pure-Rust package in a mixed
    // workspace does not, and reaches the image through corrosion from a
    // package that does — listing it here would be a configure error.
    // D3's intersection rule first: a misdeclared package must not simply fall
    // out of the loop below, silently (RFC-0094 D3, phase-439 W3).
    crate::routing::check_declarations(&discovered.packages)?;

    let mut subdirs: Vec<(String, String)> = Vec::new();
    // cmake packages the spec left out (another board's entries, a
    // framework's), named when nothing is left so the refusal says why.
    let mut left_out: Vec<&str> = Vec::new();
    for pkg in &discovered.packages {
        // RFC-0094 D3 (phase-439 W3) — the declaration picks the driver, file
        // presence only decides participation. Was
        // `!pkg.dir.join("CMakeLists.txt").is_file()`: one probe answering both
        // questions, so a crate whose `CMakeLists.txt` is a sibling harness
        // became a subdirectory of the workspace root on the strength of the
        // file existing.
        if !crate::routing::route(pkg).cmake_subdir {
            continue;
        }
        if spec.excluded.contains(&pkg.dir) {
            left_out.push(&pkg.name);
            continue;
        }
        // One predicate with stage 3.5's union (phase-530 W3): an INTERFACE
        // package (issue 0862) is never a subdir either; see `is_subdir`.
        if !is_subdir(pkg, &spec.excluded) {
            continue;
        }
        // Relative to the WORKSPACE, not to this file.
        //
        // `nano_ros_workspace` hands SUBDIRS to `nros ws order --workspace
        // <root> --subdir <s>`, which resolves each against the workspace and
        // walks it for `package.xml`. A hand-written root sits AT the workspace
        // root, so the two bases coincide and nothing distinguished them; this
        // root sits in `build/<coord>/`, and manifest-relative paths made the
        // ordering tool look inside the build directory ("no package.xml under
        // .../build/posix-zenoh"). Workspace-relative is also what a reader
        // wants to see: `src/talker_pkg`, not `../../src/talker_pkg`.
        let rel = super::paths::relative_or_err(&spec.workspace, &pkg.dir)?;
        subdirs.push((rel, pkg.name.clone()));
    }
    // GitHub #6850 -- only when the bringup registers no Rust node either: a
    // pure-Rust image on a `link_kind = "cmake"` board adds no subdir, and the
    // workspace's other CMake packages (another bringup's C twins, a message
    // package) are left out of it as they are of any image.
    if subdirs.is_empty() && !left_out.is_empty() && spec.cargo_nodes.is_empty() {
        return Err(format!(
            "no cmake package of this workspace belongs to this image: {} {} left out as \
             another board's or a framework's entry (a `DEPLOY <target>` in a package's \
             CMakeLists.txt names the board it is for). A node package a bringup deploys \
             names no `DEPLOY`.",
            left_out.join(", "),
            if left_out.len() == 1 { "was" } else { "were" }
        ));
    }
    // #6204: a root with no subdir still has work when the bringup's Rust
    // nodes register through `CARGO_NODES`. That is the pure-Rust image on a
    // board whose CMake toolchain links it (`link_kind = "cmake"`), the only
    // road that reaches such a board's linker.
    if subdirs.is_empty() && spec.cargo_nodes.is_empty() {
        return Err(
            // History: phase-383 W3.
            "no cmake packages in this workspace — nothing for a cmake root to \
             add_subdirectory. A pure-Rust workspace builds through the cargo \
             root instead."
                .to_string(),
        );
    }
    // Sorted for byte-identical output (W3.c). ORDER_FROM_DEPENDS re-derives
    // the BUILD order from each package's `<depend>` tags, so the order written
    // here carries no meaning and must not churn.
    subdirs.sort();

    // ONE translation, used everywhere the platform is emitted: the `set()`
    // and the `nano_ros_workspace(PLATFORM …)` argument both feed
    // `nros_feature_set`, and fixing only one leaves the other failing with the
    // same message from a different line — which is what happened.
    // The token is the platform kind's own cmake spelling
    // (`PlatformKind::cmake_feature_set`), never the kebab form with `-`
    // replaced: that produced `bare_metal`, which `nros_feature_set` refuses.
    let cmake_platform =
        crate::orchestration::board_descriptor::PlatformKind::from_kebab(&spec.platform)
            .map(|k| k.cmake_feature_set())
            .ok_or_else(|| {
                format!(
                    "cmake root: platform `{}` is no platform kind this CLI knows",
                    spec.platform
                )
            })?;

    let mut out = String::new();
    out.push_str(GENERATED_HEADER);
    out.push_str(
        // History: phase-383 W3.c.
        "#\n\
         # Regenerated on every build. Edit the workspace, not this file.\n\
         #\n\
         # Paths are RELATIVE and the subdir list is SORTED, so this file is\n\
         # byte-identical across machines. Build ORDER comes\n\
         # from ORDER_FROM_DEPENDS, not from the order written here.\n\n",
    );
    out.push_str("cmake_minimum_required(VERSION 3.22)\n\n");

    // RFC-0144 D2 -- read by the board's toolchain file, which project() runs,
    // so these precede it like the toolchain file itself.
    if let Some(loader) = &spec.dynamic_loader {
        out.push_str(&format!(
            "# The image links dynamically, through the device's loader.\n\
             set(NROS_LINK_MODE dynamic)\n\
             set(NROS_DYNAMIC_LOADER \"{loader}\")\n\n"
        ));
    }

    // The toolchain file must precede project(): that call runs the first
    // compiler probe, and a toolchain set afterwards is a toolchain nobody used.
    if let Some(tc) = &spec.toolchain_file {
        let abs = spec.nano_ros_root.join(tc);
        let rel = super::paths::relative(manifest_dir, &abs)
            .ok_or_else(|| format!("cannot express toolchain file {} relatively", abs.display()))?;
        out.push_str(&format!(
            "# Before project(): that call is the first compiler probe, so a\n\
             # toolchain file set after it is one nobody used.\n\
             if(NOT CMAKE_TOOLCHAIN_FILE)\n    \
             set(CMAKE_TOOLCHAIN_FILE \"${{CMAKE_CURRENT_LIST_DIR}}/{rel}\")\nendif()\n\n"
        ));
    }

    // W4.c — the user preamble, if the bringup ships one.
    out.push_str(
        "# W4.c — optional user preamble (`<bringup>/cmake/preamble.cmake`).\n\
         # For what the builder cannot derive: `find_package(Eigen3 REQUIRED)`\n\
         # in autoware-safety-island's root is the motivating case.\n\
         if(DEFINED NROS_WS_PREAMBLE AND EXISTS \"${NROS_WS_PREAMBLE}\")\n    \
         include(\"${NROS_WS_PREAMBLE}\")\nendif()\n\n",
    );

    // A root for ONE package of a bringup-less workspace (`nros build`'s package
    // mode, phase-445 W5) names no system; it takes the package's name.
    let project = if spec.system.is_empty() {
        subdirs
            .first()
            .map_or_else(|| "workspace".to_string(), |(_, n)| n.clone())
    } else {
        spec.system.clone()
    };
    out.push_str(&format!(
        "project({}_nros_workspace LANGUAGES C CXX)\n\n",
        sanitize(&project)
    ));
    // BOARD and PLATFORM before `find_package(nano_ros)`, not after.
    //
    // A hand-written root receives them on the command line, so they are set
    // before anything runs; the package config and the netstack resolution read
    // them. Emitting them AFTER the find_package meant nros-cpp was configured
    // without knowing the board: the `freertos-posix` image built zenoh-pico's
    // freertos/lwip backend instead of its POSIX one, and the failure surfaced
    // only at link, as a wall of `undefined reference to lwip_*` from an
    // archive that had no business containing lwIP code at all.
    // cmake's platform vocabulary is snake_case; the board catalog's is kebab.
    //
    // `nros_feature_set` accepts `threadx_linux` / `threadx_riscv64` /
    // `nuttx_armv7a`; `PlatformKind::kebab()` produces `threadx-linux`. Emitting
    // the kebab form fails the configure outright —
    //
    //   nros_feature_set: unknown PLATFORM 'threadx-linux'
    //
    // — which is the good outcome: the pre-migration fixture row passed a THIRD
    // spelling (`threadx`, the generic one), and a silently accepted wrong
    // platform picks a different feature set. Every token in that function's
    // accepted list is the kebab form with `-` replaced, so this is a
    // translation between two vocabularies rather than a guess.
    out.push_str(&format!(
        "set(NROS_PLATFORM {cmake_platform} CACHE STRING \"\" FORCE)\n"
    ));
    if let Some(board) = &spec.board {
        out.push_str(&format!(
            "set(NROS_BOARD {board} CACHE STRING \"\" FORCE)\n"
        ));
    }
    out.push('\n');

    // W4.a — promote the NuttX trees out of the environment.
    //
    // The hand-written roots did this by hand, and the module doc has always
    // said this emitter would; it did not. `nros-nuttx.cmake` reads the CACHE
    // variables, and an `$ENV{}` value does not reach a directory scope that
    // never sets it.
    if spec.platform == "nuttx" {
        out.push_str(
            "# W4.a — the promotion the hand-written roots did by hand.\n\
             if(DEFINED ENV{NUTTX_DIR} AND NOT NUTTX_DIR)\n\
             \x20   set(NUTTX_DIR \"$ENV{NUTTX_DIR}\" CACHE PATH \"NuttX kernel tree\")\n\
             endif()\n\
             if(DEFINED ENV{NUTTX_APPS_DIR} AND NOT NUTTX_APPS_DIR)\n\
             \x20   set(NUTTX_APPS_DIR \"$ENV{NUTTX_APPS_DIR}\" CACHE PATH \"NuttX apps tree\")\n\
             endif()\n\n",
        );
    }

    // Issue 1111 — where a C++ package finds a WORKSPACE-LOCAL interface
    // package.
    //
    // An interface package is deliberately NOT a subdir (see the loop above,
    // issue 0862), so a component's `find_package(my_msgs REQUIRED)` resolves
    // through the compat layer's Find-stub, which scans
    // `NROS_INTERFACE_SEARCH_PATH`. The hand-written roots set it — the
    // documented shape in `NanoRosGenerateInterfaces.cmake` is
    // `set(NROS_INTERFACE_SEARCH_PATH "${CMAKE_SOURCE_DIR}/src")` — and this
    // emitter did not, so a workspace whose C++ node consumes its own msg
    // package configured fine with `nros ws env` sourced and failed with a raw
    // cmake "Could not find a package configuration file provided by
    // <pkg>" without it. The builder knows the workspace root (it writes
    // WORKSPACE_ROOT below), so it can answer the question rather than leaving
    // it to the caller's environment — which is also the rule the tree already
    // follows for knobs: a value that arrives through a dependency edge cannot
    // be poisoned by an ambient variable.
    //
    // MUST precede `find_package(nano_ros)`: the compat layer reads this while
    // it is being included, and the ordering is the hand-written roots' own.
    //
    // Prepends rather than assigns, so a caller who HAS sourced
    // `nros ws env` (or set it for an out-of-workspace package tree) keeps
    // their entry and its precedence — earlier roots win the shadowing order.
    // History: Issue 1111.
    // Issue 3141 -- and the workspace's other interface roots after it.
    let roots = interface_roots_rel(
        manifest_dir,
        &spec.workspace,
        &spec.base_paths,
        &spec.workspace.join("src"), // source-root: resolver-home
    )?;
    out.push_str(&interface_search_path_cmake(&roots));

    if spec.images_only {
        // Issue 2841. Before find_package, so every registration sees it.
        out.push_str(
            "# This configure exists for its images' own configuration, so it\n\
             # builds those images only, never a component's own executable.\n\
             set(NROS_CONFIGURE_BUILDS_IMAGES_ONLY ON)\n\n",
        );
    }
    if spec.image_env {
        // Before find_package: the Corrosion imports inside it attach the
        // carrier (`nros_board_facts_env` -> `nros_image_env_attach`).
        out.push_str(&format!(
            // History: phase-481 W4, RFC-0098 D12, issue 1712.
            "# This configure's images state `[image.<id>] env`; every cargo\n\
             # command it spawns gets the rows, below an exported variable.\n\
             set_property(GLOBAL PROPERTY NROS_IMAGE_ENV_CONFIG\n\
             \x20   \"${{CMAKE_CURRENT_LIST_DIR}}/{IMAGE_ENV_FILE}\")\n\n"
        ));
    }
    // phase-517 W5 — the image's RMW in the CACHE as well as in BACKEND below.
    // Otherwise nano-ros's own `NROS_RMW` default (`zenoh`) is what the first
    // configure caches, and every re-configure after it reads that default
    // back as a user's `-DNROS_RMW=zenoh` and warns that BACKEND overrode it.
    // FORCE because this file is generated from `system.toml`, which is where
    // the RMW is chosen.
    out.push_str(&format!(
        "set(NROS_RMW \"{}\" CACHE STRING \"RMW backend (from system.toml)\" FORCE)\n",
        spec.rmw
    ));
    out.push_str("find_package(nano_ros REQUIRED COMPONENTS workspace)\n");
    out.push('\n');

    if let Some(id) = &spec.owned_identity {
        out.push_str(
            // History: RFC-0071 D19.
            "# The identity this configure's OWNED entries state. An\n\
             # owned entry is a subdirectory whose own CMakeLists builds the image, so\n\
             # it reads these from the directory scope, applied by the macro a leaf's\n\
             # system.toml goes through.\n",
        );
        if let Some(deploy) = &id.deploy {
            out.push_str(&format!("set(NROS_DEPLOY \"{deploy}\")\n"));
        }
        // Issue 2750: board facts are asked for an IMAGE, by its key.
        if let Some(image) = &id.image {
            out.push_str(&format!("set(NROS_LEAF_IMAGE_ID \"{image}\")\n"));
        }
        if id.locator.is_some() || id.domain_id.is_some() {
            if let Some(l) = &id.locator {
                out.push_str(&format!("set(NROS_LEAF_LOCATOR \"{l}\")\n"));
            }
            if let Some(d) = id.domain_id {
                out.push_str(&format!("set(NROS_LEAF_DOMAIN_ID \"{d}\")\n"));
            }
            out.push_str("nros_apply_leaf_identity()\n");
        }
        out.push('\n');
    }
    if let Some(c) = spec.owned_census.as_ref().filter(|c| c.declared_only) {
        let ws_rel = super::paths::relative_or_err(manifest_dir, &spec.workspace)?;
        out.push_str(&format!(
            // History: Issue 2904, #7439.
            "# A host image's owned entry is sized by what its bringup DECLARES\n\
             # (its service families, `[lifecycle] managed_nodes`): no census, the\n\
             # host build is the census's own producer. Before the packages, so\n\
             # every reader sees it.\n\
             include(\"${{NROS_REPO_DIR}}/cmake/NanoRosLeafEntityFacts.cmake\")\n\
             get_filename_component(_nros_owned_ws \"{ws_rel}\" ABSOLUTE)\n\
             nros_record_owned_declared_facts(\n\
             \x20   BRINGUP   \"${{_nros_owned_ws}}/{bringup}\"\n\
             \x20   IMAGE     {image}\n\
             \x20   PACKAGE   \"${{_nros_owned_ws}}/{package}\")\n\n",
            bringup = c.bringup,
            image = c.image,
            package = c.package,
        ));
    } else if let Some(c) = &spec.owned_census {
        let ws_rel = super::paths::relative_or_err(manifest_dir, &spec.workspace)?;
        out.push_str(&format!(
            // History: Issue 2433.
            "# On a cross board the owned entry is sized by its own\n\
             # CENSUS (a host build of the package, run once), as a standalone C/C++\n\
             # leaf is: before the packages are added, so every reader sees it.\n\
             include(\"${{NROS_REPO_DIR}}/cmake/NanoRosLeafEntityFacts.cmake\")\n\
             get_filename_component(_nros_owned_ws \"{ws_rel}\" ABSOLUTE)\n\
             nros_record_owned_entity_facts(\n\
             \x20   BRINGUP   \"${{_nros_owned_ws}}/{bringup}\"\n\
             \x20   NAME      {name}\n\
             \x20   IMAGE     {image}\n\
             \x20   PACKAGE   \"${{_nros_owned_ws}}/{package}\"\n\
             \x20   WORKSPACE \"${{_nros_owned_ws}}\")\n\n",
            bringup = c.bringup,
            name = c.name,
            image = c.image,
            package = c.package,
        ));
    }

    // Issue 3077 -- an owned entry no arm above sizes writes no descriptor in
    // this configure, so one an earlier configure wrote (with the opt-in on)
    // is retired here, by the entry name the producers key it on.
    let sized = spec.owned_census.as_ref().map(|c| c.package.as_str());
    let retire: Vec<&str> = spec
        .owned_entries
        .iter()
        .map(String::as_str)
        .filter(|p| Some(*p) != sized)
        .collect();
    if !retire.is_empty() {
        out.push_str(
            "# An owned entry this configure does not size writes no sizing\n\
             # descriptor, so one left by an earlier configure is retired.\n\
             include(\"${NROS_REPO_DIR}/cmake/NanoRosSizingRetire.cmake\")\n",
        );
        for p in retire {
            let name = std::path::Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string());
            out.push_str(&format!("nros_sizing_descriptor_retire(ENTRY {name})\n"));
        }
        out.push('\n');
    }

    // Relative like every other path here, so the file stays byte-identical
    // across machines (W3.c).
    let ws_rel = super::paths::relative_or_err(manifest_dir, &spec.workspace)?;
    out.push_str("nano_ros_workspace(\n");
    // WHERE THE WORKSPACE IS, which is not where this file is.
    //
    // A hand-written root lives at the workspace root, so `nano_ros_workspace`
    // could read `CMAKE_SOURCE_DIR` for both. This one sits in `build/<coord>/`
    // (RFC-0065 D3/D8), and without this the bringup lookup searches the build
    // directory: "no bringup pkg named 'demo_bringup' in .../build/posix-zenoh".
    out.push_str(&format!("    WORKSPACE_ROOT \"{ws_rel}\"\n"));
    out.push_str(&format!("    BACKEND  {}\n", spec.rmw));
    out.push_str(&format!("    PLATFORM \"{}\"\n", cmake_platform));
    // No SYSTEM for a bringup-less workspace: `nano_ros_workspace` skips the
    // capability axes and the metadata step without one ("workspaces without a
    // Bringup pkg are valid"), which is exactly that case.
    if !spec.system.is_empty() {
        out.push_str(&format!("    SYSTEM   {}\n", spec.system));
        if !spec.plan {
            out.push_str("    NO_PLAN\n");
        }
    }
    // phase-530 W5 (RFC-0120 D5) — the images this root was written for, so a
    // plain `cmake -S` of it (no `nros build` to pass `-DNROS_CONFIGURED_IMAGE`)
    // can still name the ONE image its `nros configure` hook configures and
    // locates. Bare ids: machine-agnostic, like every other line here.
    if !spec.entries.is_empty() {
        out.push_str("    IMAGES");
        for e in &spec.entries {
            out.push_str(&format!(" {}", e.image));
        }
        out.push('\n');
    }
    // The Rust node packages with no CMakeLists of their own, registered from
    // the bringup's `[[component]]` rows. Workspace-relative, like SUBDIRS.
    if !spec.cargo_nodes.is_empty() {
        out.push_str("    CARGO_NODES\n");
        for n in &spec.cargo_nodes {
            let rel = super::paths::relative_or_err(&spec.workspace, &n.dir)?;
            out.push_str(&format!("        {}\n", n.cmake_args(&rel)));
        }
    }
    out.push_str("    ORDER_FROM_DEPENDS\n");
    out.push_str("    SUBDIRS\n");
    for (rel, name) in &subdirs {
        out.push_str(&format!("        \"{rel}\"   # {name}\n"));
    }
    out.push_str(")\n");

    if !spec.entries.is_empty() {
        let bringup_rel = super::paths::relative_or_err(manifest_dir, &spec.bringup_dir)?;
        // #5500: collapsed by cmake, LEXICALLY, before anything opens it. This
        // file sits in `build/<coord>/`, and `build/` may be a symlink to
        // another disk: the OS resolves `<src>/../../src/<bringup>` against
        // the symlink's TARGET, so the raw spelling named a directory that
        // does not exist. `get_filename_component(ABSOLUTE)` drops the `..`
        // against the path as written, which is the workspace the user means.
        out.push_str(&format!(
            "\nget_filename_component(_nros_bringup_dir \"{bringup_rel}\" ABSOLUTE)\n"
        ));
    }
    for e in &spec.entries {
        // History: phase-383 W4.b.
        out.push_str("\n# GENERATED entry — the package this replaces was\n");
        out.push_str("# three files, and only this call carried information. `SOURCES` is\n");
        out.push_str("# omitted deliberately: it is optional when LAUNCH is present, and the\n");
        out.push_str("# verb generates the TU that carries `main`.\n");
        out.push_str("#\n");
        out.push_str("# BOARD and DEPLOY come from the resolved image, so this entry cannot\n");
        // History: issue 0798.
        out.push_str("# disagree with the board it was generated for.\n");
        out.push_str(&format!("nano_ros_add_executable({}\n", e.name));
        if let Some(b) = &spec.board {
            out.push_str(&format!("    BOARD   {b}\n"));
        }
        out.push_str("    BRINGUP \"${_nros_bringup_dir}\"\n");
        out.push_str(&format!("    IMAGE   {}\n", e.image));
        out.push_str(&format!("    LAUNCH  {}\n", e.launch));
        for (k, v) in &e.args {
            out.push_str(&format!("    LAUNCH_ARGS {k}={v}\n"));
        }
        out.push_str(&format!("    LANG    {}\n", e.lang.as_str()));
        if let Some(p) = &e.panic {
            out.push_str(&format!("    PANIC   {p}\n"));
        }
        if let Some(d) = e.domain_id {
            out.push_str(&format!("    DOMAIN_ID {d}\n"));
        }
        if let Some(l) = &e.locator {
            out.push_str(&format!("    LOCATOR \"{l}\"\n"));
        }
        if let Some(n) = &e.image_net {
            out.push_str(&format!("    IMAGE_NET \"{n}\"\n"));
        }
        // Every one of the 57 C/C++ entries in this tree is TYPED — it routes
        // each launch node to the real executor through its component object.
        // An untyped generated entry would be a different program.
        out.push_str("    TYPED\n");
        out.push_str(&format!("    DEPLOY  {})\n", e.deploy));
    }

    Ok(out)
}

/// Issue 3141 -- the interface roots a generated CMakeLists names, relative
/// to `from`: `first` (the writer's own `<ws>/src`, spelled as it always
/// was), then every other root of [`crate::cmd::ws::interface_search_roots`]
/// in its order. A root inside the workspace is re-spelled under `workspace`
/// as given, so a symlinked workspace path relativises like `first` does.
pub(crate) fn interface_roots_rel(
    from: &Path,
    workspace: &Path,
    base_paths: &[PathBuf],
    first: &Path,
) -> Result<Vec<String>, String> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = vec![super::paths::relative_or_err(from, first)?];
    let first_canon = canon(first);
    let ws_canon = canon(workspace);
    for root in crate::cmd::ws::interface_search_roots(workspace, base_paths).unwrap_or_default() {
        if root == first_canon {
            continue;
        }
        let spelled = match root.strip_prefix(&ws_canon) {
            Ok(rest) => workspace.join(rest),
            Err(_) => root.clone(),
        };
        let rel = super::paths::relative_or_err(from, &spelled)?;
        if !out.contains(&rel) {
            out.push(rel);
        }
    }
    Ok(out)
}

/// The lines that put the workspace's own interface packages (`roots`, each
/// relative to the generated `CMakeLists.txt`) on
/// `NROS_INTERFACE_SEARCH_PATH`. Prepended, so an entry the caller already
/// exported keeps its precedence. ONE rendering for every generated
/// application: the CMake root and the generated Zephyr west app.
///
/// One root renders exactly the text it always has (issue 3141's acceptance:
/// no build dir re-configures for it). Several get one
/// `get_filename_component` each, `;`-joined ahead of `$ENV{...}`.
pub(crate) fn interface_search_path_cmake<S: AsRef<str>>(roots: &[S]) -> String {
    let header = "# The workspace's own interface packages. Prepended, so an\n\
                  # entry the caller already exported keeps its precedence.\n";
    match roots {
        [] => String::new(),
        [one] => format!(
            "{header}\
             get_filename_component(_nros_ws_src \"{src_rel}\" ABSOLUTE)\n\
             if(EXISTS \"${{_nros_ws_src}}\")\n\
             \x20   if(DEFINED ENV{{NROS_INTERFACE_SEARCH_PATH}})\n\
             \x20       set(NROS_INTERFACE_SEARCH_PATH\n\
             \x20           \"${{_nros_ws_src}};$ENV{{NROS_INTERFACE_SEARCH_PATH}}\")\n\
             \x20   else()\n\
             \x20       set(NROS_INTERFACE_SEARCH_PATH \"${{_nros_ws_src}}\")\n\
             \x20   endif()\n\
             endif()\n\n",
            src_rel = one.as_ref()
        ),
        many => {
            let mut out = header.to_string();
            let mut vars = Vec::new();
            for (i, r) in many.iter().enumerate() {
                let var = if i == 0 {
                    "_nros_ws_src".to_string()
                } else {
                    format!("_nros_ws_src_{i}")
                };
                out.push_str(&format!(
                    "get_filename_component({var} \"{}\" ABSOLUTE)\n",
                    r.as_ref()
                ));
                vars.push(format!("${{{var}}}"));
            }
            let list = crate::cmd::ws::join_search_path_cmake(&vars);
            out.push_str(&format!(
                "if(DEFINED ENV{{NROS_INTERFACE_SEARCH_PATH}})\n\
                 \x20   set(NROS_INTERFACE_SEARCH_PATH\n\
                 \x20       \"{list};$ENV{{NROS_INTERFACE_SEARCH_PATH}}\")\n\
                 else()\n\
                 \x20   set(NROS_INTERFACE_SEARCH_PATH \"{list}\")\n\
                 endif()\n\n"
            ));
            out
        }
    }
}

/// A cmake `project()` name: letters, digits and underscores only.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect()
}

/// Whether the generated root `add_subdirectory()`s `pkg`: the packages whose
/// `nano_ros_node_register()` calls fill the configure's `nros-metadata.json`.
/// ONE predicate for the root and for stage 3.5, which composes a shared
/// configure's union over the same registered population (phase-530 W3).
pub(crate) fn is_subdir(
    pkg: &cargo_nano_ros::provider_scan::WorkspacePackage,
    excluded: &BTreeSet<PathBuf>,
) -> bool {
    // RFC-0094 D3 (phase-439 W3) — the declaration picks the driver, file
    // presence only decides participation. Was
    // `!pkg.dir.join("CMakeLists.txt").is_file()`: one probe answering both
    // questions, so a crate whose `CMakeLists.txt` is a sibling harness
    // became a subdirectory of the workspace root on the strength of the
    // file existing.
    // An INTERFACE package has a CMakeLists and still must not be a subdir
    // (issue 0862). Its CMakeLists is deliberately verbatim upstream ROS —
    // `find_package(ament_cmake REQUIRED)` on line one — because it must
    // also build under `colcon`. nano-ros never configures it: `nros sync`
    // routes `rosidl_generate_interfaces` through the codegen pipeline and
    // emits the `generated/<pkg>` crate the node packages depend on.
    //
    // The hand-written roots knew this and left these packages out of
    // ~~`_ws_subdirs`~~ by hand, with a comment saying why; the derivation had
    // only "has a CMakeLists" and swept them back in. On a host WITH ROS
    // that configures and looks fine, which is why it landed — it fails
    // only where tier 1 is contracted to run, on a host with no ROS.
    // `routing::cmake_node` is that rule, shared with the driver choice in
    // `cmd/build.rs`, which had missed it.
    !excluded.contains(&pkg.dir) && crate::routing::cmake_node(pkg)
}

/// Write the root, creating `manifest_dir` if needed.
pub fn write(
    discovered: &Discovered,
    manifest_dir: &Path,
    spec: &CmakeRootSpec,
) -> Result<PathBuf, String> {
    let body = render(discovered, manifest_dir, spec)?;
    std::fs::create_dir_all(manifest_dir)
        .map_err(|e| format!("creating {}: {e}", manifest_dir.display()))?;
    let path = manifest_dir.join("CMakeLists.txt");
    // Rewrite only on change: cmake re-configures when its root is newer than
    // the cache, and a gratuitous touch costs a full reconfigure.
    if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
        std::fs::write(&path, &body).map_err(|e| format!("writing {}: {e}", path.display()))?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cargo_nano_ros::provider_scan::WorkspacePackage;

    fn pkg(root: &Path, name: &str, cmake: bool) -> WorkspacePackage {
        let dir = root.join("src").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if cmake {
            std::fs::write(dir.join("CMakeLists.txt"), "# pkg\n").unwrap();
        }
        WorkspacePackage {
            name: name.to_string(),
            dir,
            depends: Default::default(),
            build_depends: Default::default(),
            build_type: None,
        }
    }

    /// A package carrying a `<build_type>` declaration (RFC-0094 D3), and
    /// optionally a `Cargo.toml` beside its `CMakeLists.txt`.
    fn declared(root: &Path, name: &str, cargo: bool, cmake: bool, bt: &str) -> WorkspacePackage {
        let mut p = pkg(root, name, cmake);
        if cargo {
            std::fs::write(p.dir.join("Cargo.toml"), "[package]\n").unwrap();
        }
        p.build_type = Some(bt.to_string());
        p
    }

    fn discovered(packages: Vec<WorkspacePackage>) -> Discovered {
        Discovered {
            packages,
            cargo_only: Default::default(),
            warnings: Vec::new(),
            host: Default::default(),
        }
    }

    fn spec(root: &Path) -> CmakeRootSpec {
        CmakeRootSpec {
            image_env: false,
            images_only: false,
            workspace: root.to_path_buf(),
            base_paths: Vec::new(),
            system: "demo_bringup".to_string(),
            bringup_dir: root.join("src").join("demo_bringup"),
            plan: true,
            owned_identity: None,
            owned_census: None,
            owned_entries: Vec::new(),
            platform: "posix".to_string(),
            board: None,
            rmw: "zenoh".to_string(),
            toolchain_file: None,
            dynamic_loader: None,
            nano_ros_root: PathBuf::from("/nros"),
            excluded: Default::default(),
            entries: Vec::new(),
            cargo_nodes: Vec::new(),
        }
    }

    /// Every platform kind's cmake token is one `nros_feature_set()` accepts,
    /// so a generated root never fails configure on its own `PLATFORM`. The
    /// accepted set is read from cmake/NanoRosFeatureSet.cmake, not restated.
    #[test]
    fn every_platform_kinds_cmake_token_is_one_nros_feature_set_accepts() {
        use crate::orchestration::board_descriptor::PlatformKind;
        // Read at RUN time, not `include_str!`: a compile-time read puts
        // `cmake/` in the CLI's freshness closure (cli-source-dirs.txt), and
        // every cmake edit would then re-stale the CLI and every fixture.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../cmake/NanoRosFeatureSet.cmake");
        let fs = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let accepted: Vec<&str> = fs
            .split("_FS_PLATFORM STREQUAL \"")
            .skip(1)
            .filter_map(|t| t.split('"').next())
            .collect();
        assert!(accepted.contains(&"baremetal"), "probe read {accepted:?}");
        for kind in [
            PlatformKind::Posix,
            PlatformKind::Freertos,
            PlatformKind::BareMetal,
            PlatformKind::Nuttx,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
            PlatformKind::Stm32,
        ] {
            assert_eq!(PlatformKind::from_kebab(kind.kebab()), Some(kind));
            let token = kind.cmake_feature_set();
            assert!(
                accepted.contains(&token),
                "{kind:?} -> `{token}`, which nros_feature_set refuses (accepts {accepted:?})"
            );
        }
    }

    /// A bare-metal image's root names `baremetal`, never `bare_metal`
    /// (the C Tutorial on mps2-an385 failed configure on exactly that).
    #[test]
    fn a_bare_metal_root_names_the_platform_nros_feature_set_accepts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let node = pkg(root, "c_talker", true);
        let mut sp = spec(root);
        sp.platform = "bare-metal".to_string();
        let out = render(&discovered(vec![node]), &root.join("build/bm"), &sp).unwrap();
        assert!(out.contains("set(NROS_PLATFORM baremetal CACHE"), "{out}");
        assert!(out.contains("PLATFORM \"baremetal\""), "{out}");
        assert!(!out.contains("bare_metal"), "{out}");
    }

    /// Issue 2841 -- a configure that exists for its images' configuration
    /// says so before `find_package`, so every registration reads it; the
    /// default configure says nothing and builds component executables.
    #[test]
    fn a_configured_root_builds_its_images_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let node = pkg(root, "c_talker", true);
        let mut sp = spec(root);
        let plain = render(&discovered(vec![node.clone()]), &root.join("build/p"), &sp).unwrap();
        assert!(
            !plain.contains("NROS_CONFIGURE_BUILDS_IMAGES_ONLY"),
            "{plain}"
        );
        sp.images_only = true;
        let out = render(&discovered(vec![node]), &root.join("build/c"), &sp).unwrap();
        let set = out
            .find("set(NROS_CONFIGURE_BUILDS_IMAGES_ONLY ON)")
            .unwrap_or_else(|| panic!("{out}"));
        let fp = out.find("find_package(nano_ros").unwrap();
        assert!(set < fp, "set after find_package:\n{out}");
    }

    /// Issue 2433 -- on a cross board the census of the owned entry sizes
    /// the image, recorded after find_package and before the packages; a
    /// configure with no owned census records nothing.
    #[test]
    fn an_owned_entry_on_a_cross_board_is_sized_by_its_census() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "c_talker", true)]);
        let mut sp = spec(root);
        sp.owned_census = Some(OwnedCensus {
            bringup: "src/tx_bringup".to_string(),
            name: "tx_bringup".to_string(),
            image: "threadx-linux".to_string(),
            package: "src/c_talker".to_string(),
            declared_only: false,
        });
        let out = render(&d, &root.join("build/tx"), &sp).unwrap();
        let census = out.find("nros_record_owned_entity_facts(").expect(&out);
        assert!(out.contains("IMAGE     threadx-linux\n"), "{out}");
        assert!(out.contains("/src/tx_bringup\""), "{out}");
        assert!(out.contains("/src/c_talker\""), "{out}");
        assert!(out.find("find_package(nano_ros").unwrap() < census, "{out}");
        assert!(census < out.find("nano_ros_workspace(").unwrap(), "{out}");

        let none = render(&d, &root.join("build/tx"), &spec(root)).unwrap();
        assert!(!none.contains("nros_record_owned_entity_facts"), "{none}");
    }

    /// Issue 3077: an owned entry with no sizing arm retires its descriptor;
    /// the one a census arm sizes does not.
    #[test]
    fn an_owned_entry_no_arm_sizes_retires_its_stale_descriptor() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "c_talker", true)]);
        let mut sp = spec(root);
        sp.owned_entries = vec!["src/c_talker".to_string()];
        let out = render(&d, &root.join("build/x"), &sp).unwrap();
        let retire = out
            .find("nros_sizing_descriptor_retire(ENTRY c_talker)")
            .expect(&out);
        assert!(retire < out.find("nano_ros_workspace(").unwrap(), "{out}");

        sp.owned_census = Some(OwnedCensus {
            bringup: "src/b".to_string(),
            name: "b".to_string(),
            image: "linux".to_string(),
            package: "src/c_talker".to_string(),
            declared_only: false,
        });
        let sized = render(&d, &root.join("build/x"), &sp).unwrap();
        assert!(!sized.contains("nros_sizing_descriptor_retire"), "{sized}");
        assert!(
            !render(&d, &root.join("build/x"), &spec(root))
                .unwrap()
                .contains("nros_sizing_descriptor_retire")
        );
    }

    /// When every cmake package was left out as another board's entry, the
    /// refusal names them instead of calling the workspace pure Rust.
    #[test]
    fn a_root_whose_packages_were_all_left_out_names_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let node = pkg(root, "nx_node", true);
        let mut sp = spec(root);
        sp.excluded.insert(node.dir.clone());
        let e = render(&discovered(vec![node]), &root.join("build/nuttx"), &sp).unwrap_err();
        assert!(e.contains("nx_node was left out"), "{e}");
        assert!(!e.contains("pure-Rust"), "{e}");
    }

    #[test]
    fn subdirs_are_relative_and_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "zzz_pkg", true), pkg(root, "aaa_pkg", true)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        // Workspace-relative, not manifest-relative — see the note at the
        // computation. A hand-written root cannot tell the difference; this one
        // can, and got it wrong.
        assert!(body.contains("\"src/aaa_pkg\""), "{body}");
        assert!(
            !body.contains("\"../../src/aaa_pkg\""),
            "subdirs must not be relative to the generated file: {body}"
        );
        assert!(
            !body.contains(root.to_str().unwrap()),
            "no absolute path (W3.c): {body}"
        );
        let a = body.find("aaa_pkg").unwrap();
        let z = body.find("zzz_pkg").unwrap();
        assert!(a < z, "sorted: {body}");
    }

    #[test]
    fn the_interface_search_path_precedes_find_package_nano_ros() {
        // Issue 1111. An interface package is not a subdir, so a component's
        // `find_package(my_msgs)` resolves through the compat layer's
        // Find-stub, which reads `NROS_INTERFACE_SEARCH_PATH`. The layer reads
        // it while it is being INCLUDED, so a value set after
        // `find_package(nano_ros)` is a value nobody used — the same shape as
        // the toolchain-after-project() bug below.
        //
        // Compares LINE positions among non-comment lines: the explanatory
        // comment above the block names `find_package(nano_ros)`, and a naive
        // substring search matches that first.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        let code: Vec<&str> = body
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();
        let set = code
            .iter()
            .position(|l| l.contains("set(NROS_INTERFACE_SEARCH_PATH"))
            .unwrap_or_else(|| panic!("the root must set the search path: {body}"));
        let fp = code
            .iter()
            .position(|l| l.contains("find_package(nano_ros"))
            .unwrap_or_else(|| panic!("no find_package(nano_ros): {body}"));
        assert!(
            set < fp,
            "NROS_INTERFACE_SEARCH_PATH must precede find_package(nano_ros): {body}"
        );
        // Workspace-relative, never absolute (W3.c) — the file must stay
        // byte-identical across machines.
        assert!(
            !body.contains(root.to_str().unwrap()),
            "no absolute path: {body}"
        );
        // An entry the caller already exported keeps its precedence.
        assert!(
            body.contains("$ENV{NROS_INTERFACE_SEARCH_PATH}"),
            "must prepend to, not clobber, a caller's value: {body}"
        );
    }

    #[test]
    fn the_toolchain_file_precedes_project() {
        // project() runs the first compiler probe, so a toolchain set after it
        // is a toolchain nobody used — the bug every hand-written root guards
        // against with a comment.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let mut s = spec(root);
        s.toolchain_file = Some("cmake/toolchain/arm-freertos-armcm3.cmake".to_string());
        s.board = Some("mps2-an385-freertos".to_string());
        s.platform = "freertos".to_string();
        let body = render(&d, &root.join("build/freertos"), &s).expect("renders");
        // Compare LINE positions among non-comment lines: the explanatory
        // comment above the toolchain block legitimately contains the text
        // "project(", and a naive substring search matches that first.
        let code: Vec<&str> = body
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();
        let tc = code
            .iter()
            .position(|l| l.contains("CMAKE_TOOLCHAIN_FILE"))
            .expect("toolchain emitted");
        let proj = code
            .iter()
            .position(|l| l.starts_with("project("))
            .expect("project emitted");
        assert!(tc < proj, "toolchain must precede project(): {body}");
    }

    #[test]
    fn a_host_board_emits_no_toolchain_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(!body.contains("CMAKE_TOOLCHAIN_FILE"), "{body}");
    }

    /// Issue 2754 -- a kept package using a left-out one it never `<depend>`s
    /// on is refused, naming the package.xml line; a comment mentioning it,
    /// or a name that only shares a prefix, is not a use.
    #[test]
    fn a_kept_package_using_a_left_out_one_is_refused_with_the_depend_to_add() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let user = pkg(root, "user_pkg", true);
        std::fs::write(
            user.dir.join("CMakeLists.txt"),
            "find_package( support_lib REQUIRED)\ntarget_link_libraries(x support_lib::core)\n",
        )
        .unwrap();
        let quiet = pkg(root, "quiet_pkg", true);
        std::fs::write(
            quiet.dir.join("CMakeLists.txt"),
            "# find_package(support_lib)\nfind_package(support_lib_extra)\n",
        )
        .unwrap();
        let support = pkg(root, "support_lib", true);
        let kept: BTreeSet<PathBuf> = [user.dir.clone(), quiet.dir.clone()].into_iter().collect();
        let d = discovered(vec![user, quiet, support]);
        let e = refuse_undeclared_workspace_uses(&d, &kept, "demo_bringup").unwrap_err();
        assert!(e.contains("`user_pkg` uses `support_lib`"), "{e}");
        assert!(e.contains("add `<depend>support_lib</depend>`"), "{e}");
        assert!(!e.contains("quiet_pkg"), "{e}");
        assert_eq!(e.matches("uses `").count(), 1, "{e}");
        // Everything kept: nothing is refused.
        let all: BTreeSet<PathBuf> = d.packages.iter().map(|p| p.dir.clone()).collect();
        refuse_undeclared_workspace_uses(&d, &all, "demo_bringup").unwrap();
    }

    #[test]
    fn a_namespaced_target_alone_is_a_use() {
        assert!(uses_package(
            "target_link_libraries(a lib_x::lib_x)",
            "lib_x"
        ));
        assert!(!uses_package(
            "target_link_libraries(a my_lib_x::y)",
            "lib_x"
        ));
        assert!(!uses_package("find_package(lib_xy)", "lib_x"));
    }

    #[test]
    fn a_rust_only_package_is_not_a_subdir() {
        // It has no CMakeLists; listing it would be a configure error. It
        // reaches the image through corrosion from a package that does.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "c_pkg", true), pkg(root, "rust_pkg", false)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(body.contains("c_pkg"), "{body}");
        assert!(!body.contains("rust_pkg"), "{body}");
    }

    /// phase-530 W5 review -- the packages the root `add_subdirectory()`s are
    /// what its configure REGISTERS, so they are what stage 3.5 composes the
    /// seed over (`RegisteredScope::RootPackages`). One predicate for both: an
    /// excluded package (another board's entry, a framework entry), a
    /// non-cmake package and an interface package are in neither. A second
    /// spelling let an excluded package's registration into the seed and not
    /// into the configure, and the promise check refused the configure.
    #[test]
    fn the_root_subdir_set_is_the_set_render_emits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let talker = pkg(root, "talker_pkg", true);
        let other_entry = pkg(root, "other_board_entry", true);
        let rust_only = pkg(root, "rust_pkg", false);
        let msgs = pkg(root, "my_msgs", true);
        std::fs::write(
            msgs.dir.join("package.xml"),
            "<package><member_of_group>rosidl_interface_packages</member_of_group></package>",
        )
        .unwrap();
        let d = discovered(vec![talker, other_entry.clone(), rust_only, msgs]);
        let mut sp = spec(root);
        sp.excluded.insert(other_entry.dir.clone());

        let names = root_subdir_names(&d, &sp.excluded);
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            vec!["talker_pkg".to_string()]
        );
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        assert!(body.contains("# talker_pkg"), "{body}");
        for gone in ["other_board_entry", "rust_pkg", "my_msgs"] {
            assert!(!body.contains(&format!("# {gone}")), "{gone}: {body}");
        }
    }

    #[test]
    fn a_generated_root_names_its_images_to_the_configure_hook() {
        // phase-530 W5 (RFC-0120 D5): a plain `cmake -S` of this root has no
        // `nros build` to pass `-DNROS_CONFIGURED_IMAGE`, so the root states
        // the images it was written for and `nano_ros_workspace()`'s hook
        // configures (and locates) the one it names.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        let entry = |image: &str| CmakeEntry {
            name: format!("{image}_entry"),
            image: image.to_string(),
            launch: "default".to_string(),
            args: vec![],
            lang: Language::C,
            deploy: "linux".to_string(),
            panic: None,
            domain_id: None,
            locator: None,
            image_net: None,
        };
        sp.entries = vec![entry("linux")];
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        let call = body
            .split("nano_ros_workspace(")
            .nth(1)
            .and_then(|b| b.split(')').next())
            .unwrap_or_else(|| panic!("no nano_ros_workspace call: {body}"));
        assert!(call.contains("    IMAGES linux\n"), "{body}");

        sp.entries = vec![entry("a"), entry("b")];
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        assert!(body.contains("    IMAGES a b\n"), "{body}");

        sp.entries = vec![];
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        assert!(!body.contains("IMAGES"), "no entry, no claim: {body}");
    }

    /// Issue 3121 -- a generated entry's `BRINGUP` is the bringup the planner
    /// found, which a `--base-paths` root may hold outside `src/`; it was
    /// `<workspace>/src/<system>` whatever the roots were.
    #[test]
    fn a_generated_entry_names_the_bringup_where_it_was_found() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        sp.bringup_dir = root.join("peers/demo_bringup");
        sp.entries = vec![CmakeEntry {
            name: "linux_entry".to_string(),
            image: "linux".to_string(),
            launch: "default".to_string(),
            args: vec![],
            lang: Language::C,
            deploy: "linux".to_string(),
            panic: None,
            domain_id: None,
            locator: None,
            image_net: None,
        }];
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        assert!(
            body.contains(
                "get_filename_component(_nros_bringup_dir \"../../peers/demo_bringup\" ABSOLUTE)"
            ),
            "{body}"
        );
        // #5500: never the raw `<src>/../..` spelling, which a symlinked
        // `build/` resolves against the link's target.
        assert!(body.contains("BRINGUP \"${_nros_bringup_dir}\""), "{body}");
        assert!(!body.contains("${CMAKE_CURRENT_SOURCE_DIR}/.."), "{body}");
    }

    #[test]
    fn a_generated_root_emits_the_entry_call_when_the_package_is_gone() {
        // W4.b. A C/C++ entry package is ONE `nano_ros_add_executable` call —
        // `SOURCES` is optional when `LAUNCH` is present because the verb
        // generates the TU carrying `main` — so there is no package to write.
        //
        // This wave was marked complete while the emitter never emitted it. The
        // existing test passed anyway, because it asserted the root MENTIONS
        // `linux_entry`, which it did as a discovered SUBDIR. Deleting the
        // hand-written package produced a workspace that built its node
        // libraries and no executable at all.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        sp.board = Some("linux".to_string());
        sp.entries = vec![CmakeEntry {
            name: "linux_robot1_entry".to_string(),
            image: String::from("img"),
            launch: "multihost.launch.xml".to_string(),
            args: vec![("host".to_string(), "robot1".to_string())],
            lang: Language::C,
            deploy: "linux".to_string(),
            panic: None,
            domain_id: None,
            locator: None,
            image_net: None,
        }];
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");

        assert!(
            body.contains("nano_ros_add_executable(linux_robot1_entry"),
            "{body}"
        );
        assert!(body.contains("LAUNCH  multihost.launch.xml"), "{body}");
        assert!(
            body.contains("LAUNCH_ARGS host=robot1"),
            "how an image selects a machine: {body}"
        );
        assert!(body.contains("BOARD   linux"), "{body}");
        assert!(body.contains("DEPLOY  linux"), "{body}");
        assert!(
            body.contains("TYPED"),
            "all 57 entries in this tree are TYPED: {body}"
        );
        // Non-comment lines only. The emitted text EXPLAINS that SOURCES is
        // omitted, so a bare `contains` matches the explanation and passes for
        // the wrong reason — the trap this phase hit twice already.
        let code: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("SOURCES"),
            "SOURCES is optional under LAUNCH and the verb writes the main: {code}"
        );
        assert!(
            !body.contains(root.to_str().unwrap()),
            "no absolute path (W3.c): {body}"
        );
    }

    #[test]
    fn an_images_domain_reaches_its_generated_entry() {
        // Issue 1946. Several images share one configure, so a domain is a
        // property of the ENTRY: the root must emit it per call, and emit
        // nothing for an image that states none (the session's default then
        // holds, as it always did).
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        sp.board = Some("mps3-an536-freertos".to_string());
        sp.entries = [("stated_entry", Some(54)), ("silent_entry", None)]
            .iter()
            .map(|(name, dom)| CmakeEntry {
                name: (*name).to_string(),
                image: String::from("img"),
                launch: "talker.launch.xml".to_string(),
                args: vec![],
                lang: Language::Cpp,
                deploy: "mps3-an536-freertos".to_string(),
                panic: None,
                domain_id: *dom,
                locator: None,
                image_net: None,
            })
            .collect();
        let body = render(&d, &root.join("build/freertos"), &sp).expect("renders");
        let call = |name: &str| -> String {
            let start = body
                .find(&format!("nano_ros_add_executable({name}"))
                .expect(name);
            let rest = &body[start..];
            rest[..rest.find(')').unwrap()].to_string()
        };
        assert!(call("stated_entry").contains("DOMAIN_ID 54"), "{body}");
        assert!(!call("silent_entry").contains("DOMAIN_ID"), "{body}");
    }

    #[test]
    fn an_images_locator_and_network_reach_its_generated_entry() {
        // Phase-535 W3. The two images of a pair share a configure and differ
        // in the router they dial and the address they hold, so both are
        // emitted per call, and nothing for an image that states neither.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        sp.board = Some("mps2-an385-freertos".to_string());
        sp.entries = [
            (
                "stated_entry",
                Some("tcp/10.0.2.2:7900"),
                Some("eth0,ethernet,qemu,10.0.2.10,24,10.0.2.2,02:00:00:00:00:0a,slirp"),
            ),
            ("silent_entry", None, None),
        ]
        .iter()
        .map(|(name, loc, net)| CmakeEntry {
            name: (*name).to_string(),
            image: String::from("img"),
            launch: "talker.launch.xml".to_string(),
            args: vec![],
            lang: Language::C,
            deploy: "mps2-an385-freertos".to_string(),
            panic: None,
            domain_id: None,
            locator: loc.map(str::to_string),
            image_net: net.map(str::to_string),
        })
        .collect();
        let body = render(&d, &root.join("build/freertos"), &sp).expect("renders");
        let call = |name: &str| -> String {
            let start = body
                .find(&format!("nano_ros_add_executable({name}"))
                .expect(name);
            let rest = &body[start..];
            rest[..rest.find("DEPLOY").unwrap()].to_string()
        };
        assert!(
            call("stated_entry").contains("LOCATOR \"tcp/10.0.2.2:7900\""),
            "{body}"
        );
        assert!(
            call("stated_entry").contains("IMAGE_NET \"eth0,ethernet,qemu,10.0.2.10,"),
            "{body}"
        );
        assert!(!call("silent_entry").contains("LOCATOR"), "{body}");
        assert!(!call("silent_entry").contains("IMAGE_NET"), "{body}");
    }

    #[test]
    fn two_images_differing_only_in_args_render_differently() {
        // Issue 1136. `linux_robot1` and `linux_robot2` share a board, a
        // launch file, a language and a deploy — `args` is the ONLY thing that
        // distinguishes them, and it is what picks the per-host `[[model]]`
        // variant. Stop emitting it and the two calls become the same call:
        // two binaries, one program, no error anywhere. The resolver half is
        // `model_location::per_host_images_resolve_to_distinct_models`.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "talker_pkg", true)]);
        let mut sp = spec(root);
        sp.board = Some("linux".to_string());
        sp.entries = ["robot1", "robot2"]
            .iter()
            .map(|host| CmakeEntry {
                name: format!("native_{host}_entry"),
                image: String::from("img"),
                launch: "multihost.launch.xml".to_string(),
                args: vec![("host".to_string(), (*host).to_string())],
                lang: Language::C,
                deploy: "linux".to_string(),
                panic: None,
                domain_id: None,
                locator: None,
                image_net: None,
            })
            .collect();
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");

        let calls: Vec<&str> = body.split("nano_ros_add_executable(").skip(1).collect();
        assert_eq!(calls.len(), 2, "{body}");
        // Compare with the target NAME removed: that difference is free, and
        // the question is whether anything the BUILD reads differs too.
        let strip = |c: &str| {
            c.replacen("linux_robot1_entry", "", 1)
                .replacen("linux_robot2_entry", "", 1)
        };
        assert_ne!(
            strip(calls[0]),
            strip(calls[1]),
            "the two per-host images render identically apart from their target \
             name — they resolve one model and are one program: {body}"
        );
    }

    #[test]
    fn no_entry_is_emitted_while_the_package_still_exists() {
        // The property that makes D13's migration incremental: two targets of
        // one name would collide, so the emitter stays silent until the
        // hand-written package is deleted.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "linux_entry", true)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(
            !body.contains("nano_ros_add_executable"),
            "a hand-written entry is a SUBDIR; do not emit a second one: {body}"
        );
    }

    #[test]
    fn an_excluded_entry_is_omitted() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let zephyr = pkg(root, "zephyr_entry", true);
        let d = discovered(vec![pkg(root, "linux_entry", true), zephyr.clone()]);
        let mut s = spec(root);
        s.excluded = [zephyr.dir.clone()].into_iter().collect();
        let body = render(&d, &root.join("build/posix"), &s).expect("renders");
        assert!(body.contains("linux_entry"), "{body}");
        assert!(!body.contains("zephyr_entry"), "{body}");
    }

    /// RFC-0071 D19 — a root with nothing to plan still names its bringup,
    /// whose `[system] features` are the runtime's capability axes, and says
    /// NO_PLAN. Dropping SYSTEM instead built a C parameters example without
    /// `param_services`, which `nano_ros_workspace` refuses at configure.
    #[test]
    fn a_root_with_nothing_to_plan_keeps_its_system_and_says_no_plan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let mut s = spec(root);
        s.plan = false;
        let body = render(&d, &root.join("build/posix"), &s).expect("renders");
        assert!(body.contains("SYSTEM   demo_bringup"), "{body}");
        assert!(body.contains("NO_PLAN"), "{body}");
        let planned = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(!planned.contains("NO_PLAN"), "{planned}");
    }

    /// RFC-0071 D19 — an owned entry's image identity reaches its
    /// subdirectory. Without it the RTOS typed carrier (issue 1795) baked its
    /// platform default router instead of the image's `locator`.
    #[test]
    fn a_root_applies_its_owned_entries_identity_before_its_subdirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let mut s = spec(root);
        s.owned_identity = Some(OwnedIdentity {
            deploy: Some("threadx-linux".to_string()),
            locator: Some("tcp/10.0.2.2:8381".to_string()),
            domain_id: Some(3),
            image: Some("unit_test-threadx-linux".to_string()),
        });
        let body = render(&d, &root.join("build/posix"), &s).expect("renders");
        let apply = body.find("nros_apply_leaf_identity()").expect(&body);
        assert!(
            body.contains("set(NROS_LEAF_LOCATOR \"tcp/10.0.2.2:8381\")"),
            "{body}"
        );
        assert!(body.contains("set(NROS_LEAF_DOMAIN_ID \"3\")"), "{body}");
        // Issue 2433 — the board reaches the owned entry's own
        // `nano_ros_add_executable` as its deploy, before the subdirectories.
        let deploy = body
            .find("set(NROS_DEPLOY \"threadx-linux\")")
            .expect(&body);
        assert!(deploy < body.find("nano_ros_workspace(").unwrap(), "{body}");
        // Issue 2750 — board facts are asked for the IMAGE, whose key need not
        // be its board id; `NROS_DEPLOY` stays the board.
        let image = body
            .find("set(NROS_LEAF_IMAGE_ID \"unit_test-threadx-linux\")")
            .expect(&body);
        assert!(image < body.find("nano_ros_workspace(").unwrap(), "{body}");
        assert!(
            body.find("find_package(nano_ros").unwrap() < apply,
            "{body}"
        );
        assert!(apply < body.find("nano_ros_workspace(").unwrap(), "{body}");
        let none = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(!none.contains("nros_apply_leaf_identity"), "{none}");
    }

    #[test]
    fn owned_entries_of_one_configure_agree_on_their_identity_or_refuse() {
        let at = |l: &str| OwnedIdentity {
            deploy: None,
            locator: Some(l.to_string()),
            domain_id: Some(0),
            image: None,
        };
        assert_eq!(OwnedIdentity::agree(&[]), Ok(None));
        assert_eq!(
            OwnedIdentity::agree(&[("a".into(), OwnedIdentity::default())]),
            Ok(None),
            "an image stating nothing applies nothing"
        );
        let same = [("a".into(), at("tcp/x:1")), ("b".into(), at("tcp/x:1"))];
        // Issue 2750 — the first image is the one board facts are asked for;
        // the images' ids differ and are no disagreement.
        assert_eq!(
            OwnedIdentity::agree(&same),
            Ok(Some(OwnedIdentity {
                image: Some("a".into()),
                ..at("tcp/x:1")
            }))
        );
        let e = OwnedIdentity::agree(&[("a".into(), at("tcp/x:1")), ("b".into(), at("tcp/x:2"))])
            .unwrap_err();
        assert!(e.contains("`a`") && e.contains("`b`"), "{e}");
        // Issue 2750 -- two boards in one configure: refused, naming both
        // images and both boards, so the second is never built on the first
        // one's board facts.
        let on = |b: &str| OwnedIdentity {
            deploy: Some(b.to_string()),
            ..at("tcp/x:1")
        };
        let e = OwnedIdentity::agree(&[
            ("unit_test-a".into(), on("freertos-posix")),
            ("unit_test-b".into(), on("mps3-an536-freertos")),
        ])
        .unwrap_err();
        assert!(
            e.contains("`unit_test-a`")
                && e.contains("`unit_test-b`")
                && e.contains("`freertos-posix`")
                && e.contains("`mps3-an536-freertos`")
                && e.contains("different boards"),
            "{e}"
        );
    }

    #[test]
    fn the_root_orders_from_depends_not_from_the_written_order() {
        // The SET is chosen here; the ORDER is derived. phase-348 W4 made that
        // possible, and it means this file's ordering carries no meaning.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let body = render(&d, &root.join("build/posix"), &spec(root)).expect("renders");
        assert!(body.contains("ORDER_FROM_DEPENDS"), "{body}");
    }

    #[test]
    fn a_workspace_with_no_cmake_packages_points_at_the_cargo_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "rust_pkg", false)]);
        let e = render(&d, &root.join("build/posix"), &spec(root)).expect_err("nothing to add");
        assert!(e.contains("cargo root"), "{e}");
    }

    /// #6204 — the same Rust-only workspace renders once its bringup registers
    /// a Rust node: the pure-Rust image on a board whose CMake toolchain links
    /// it (`link_kind = "cmake"`) registers its nodes through `CARGO_NODES`
    /// and adds no subdir.
    #[test]
    fn a_rust_only_root_renders_when_it_registers_cargo_nodes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "rust_pkg", false)]);
        let mut s = spec(root);
        s.cargo_nodes = vec![super::super::cargo_node::CargoNodeRegistration {
            package: "rust_pkg".into(),
            dir: root.join("src/rust_pkg"),
            name: "talker".into(),
            class: "rust_pkg::Talker".into(),
        }];
        let body = render(&d, &root.join("build/posix"), &s).expect("renders");
        let call = body
            .split("nano_ros_workspace(")
            .nth(1)
            .expect("a nano_ros_workspace call");
        assert!(call.contains("CARGO_NODES"), "{body}");
        assert!(call.contains("src/rust_pkg"), "{body}");
        let subdirs = call
            .split("SUBDIRS")
            .nth(1)
            .unwrap()
            .split(')')
            .next()
            .unwrap();
        assert!(subdirs.trim().is_empty(), "no subdir to add: {body}");
    }

    /// GitHub #6850 -- the same Rust-only image in a workspace that also holds
    /// CMake packages it does not deploy (another bringup's C twin, a message
    /// package): those are left out, and the image renders with its Rust node
    /// and no subdir, as it does in a workspace that holds none.
    #[test]
    fn a_rust_only_root_renders_beside_cmake_packages_it_leaves_out() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let c_twin = pkg(root, "c_talker", true);
        let msgs = pkg(root, "demo_msgs", true);
        let mut s = spec(root);
        s.excluded.insert(c_twin.dir.clone());
        s.excluded.insert(msgs.dir.clone());
        let d = discovered(vec![pkg(root, "rust_pkg", false), c_twin, msgs]);
        s.cargo_nodes = vec![super::super::cargo_node::CargoNodeRegistration {
            package: "rust_pkg".into(),
            dir: root.join("src/rust_pkg"),
            name: "talker".into(),
            class: "rust_pkg::Talker".into(),
        }];
        let body = render(&d, &root.join("build/posix"), &s).expect("renders");
        let call = body
            .split("nano_ros_workspace(")
            .nth(1)
            .expect("a nano_ros_workspace call");
        assert!(call.contains("CARGO_NODES"), "{body}");
        assert!(!body.contains("src/c_talker"), "left out: {body}");
        assert!(!body.contains("src/demo_msgs"), "left out: {body}");
    }

    #[test]
    fn output_is_byte_identical_across_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true), pkg(root, "b_pkg", true)]);
        let dir = root.join("build/posix");
        assert_eq!(
            render(&d, &dir, &spec(root)).unwrap(),
            render(&d, &dir, &spec(root)).unwrap()
        );
    }

    #[test]
    fn writing_twice_does_not_touch_the_file() {
        // cmake reconfigures when its root outdates the cache; a gratuitous
        // touch costs a full reconfigure.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "a_pkg", true)]);
        let dir = root.join("build/posix");
        let p = write(&d, &dir, &spec(root)).expect("first");
        let m1 = std::fs::metadata(&p).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&d, &dir, &spec(root)).expect("second");
        let m2 = std::fs::metadata(&p).unwrap().modified().unwrap();
        assert_eq!(m1, m2);
    }

    // -- RFC-0094 D3 / phase-439 W3 -- the DECLARATION picks the driver ----

    /// A dual-file package declaring a CARGO build type is not a cmake
    /// subdirectory. The mirror of the cargo root's rule, and the direction the
    /// pre-W3 code got wrong the other way round: a `CMakeLists.txt` beside a
    /// crate was read as "cmake builds this package" whatever the package said.
    #[test]
    fn a_dual_file_package_declaring_cargo_is_not_a_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![
            declared(root, "c_talker_pkg", false, true, "nros_cmake"),
            declared(root, "crate_with_harness", true, true, "nros_cargo"),
        ]);
        let body = render(&d, &root.join("build/linux"), &spec(root)).expect("renders");
        assert!(body.contains("c_talker_pkg"), "{body}");
        assert!(
            !body.contains("crate_with_harness"),
            "cargo drives it; its CMakeLists is a sibling harness: {body}"
        );
    }

    /// A Rust node that ships its own CMakeLists and declares cmake keeps its
    /// subdirectory: an explicit registration wins over a derived one.
    #[test]
    fn a_dual_file_package_declaring_cmake_is_still_a_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![declared(
            root,
            "rust_heartbeat_pkg",
            true,
            true,
            "nros_cmake",
        )]);
        let body = render(&d, &root.join("build/linux"), &spec(root)).expect("renders");
        assert!(body.contains("rust_heartbeat_pkg"), "{body}");
    }

    /// Participation is still file presence, so an undeclared package behaves
    /// exactly as it did before RFC-0094.
    #[test]
    fn an_undeclared_cmake_package_is_still_a_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![pkg(root, "legacy_pkg", true)]);
        let body = render(&d, &root.join("build/linux"), &spec(root)).expect("renders");
        assert!(body.contains("legacy_pkg"), "{body}");
    }

    /// W3's acceptance, this side: loud, and naming the package.
    #[test]
    fn a_cmake_declaration_over_a_cargo_only_package_names_the_package() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let d = discovered(vec![
            declared(root, "healthy_pkg", false, true, "nros_cmake"),
            declared(root, "misdeclared_pkg", true, false, "nros_cmake"),
        ]);
        let e = render(&d, &root.join("build/linux"), &spec(root))
            .expect_err("a misdeclared participant must not be silently dropped");
        assert!(e.contains("misdeclared_pkg"), "must NAME the package: {e}");
        assert!(e.contains("CMakeLists.txt"), "and the missing file: {e}");
        assert!(!e.contains("healthy_pkg"), "and only the offender: {e}");
    }

    /// A Rust node package with no CMakeLists of its own is registered from its
    /// bringup row (`CARGO_NODES`), never added as a subdir; one that ships its
    /// own CMakeLists keeps it and is a subdir with no derived row.
    #[test]
    fn a_cargo_only_component_package_is_registered_from_its_row() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let talker = pkg(root, "c_talker_pkg", true);
        let derived = declared(root, "rust_beat_pkg", true, false, "nros_cargo");
        let explicit = declared(root, "rust_own_pkg", true, true, "nros_cmake");
        for p in [&talker, &derived, &explicit] {
            std::fs::write(p.dir.join("package.xml"), "<package/>").unwrap();
        }
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"demo\"\n\n\
             [[component]]\npkg = \"rust_beat_pkg\"\nclass = \"rust_beat_pkg::Beat\"\nname = \"beat\"\n\n\
             [[component]]\npkg = \"rust_own_pkg\"\nclass = \"rust_own_pkg::Own\"\nname = \"own\"\n\n\
             [[component]]\npkg = \"c_talker_pkg\"\nclass = \"c_talker_pkg::Talker\"\nname = \"talker\"\n",
        )
        .unwrap();
        let d = discovered(vec![talker, derived, explicit]);
        let mut sp = spec(root);
        sp.cargo_nodes = root_cargo_nodes(&d, &sp.excluded, &bringup).unwrap();
        assert_eq!(sp.cargo_nodes.len(), 1, "{:?}", sp.cargo_nodes);
        let body = render(&d, &root.join("build/posix"), &sp).expect("renders");
        assert!(
            body.contains(
                "    CARGO_NODES\n        rust_beat_pkg \"src/rust_beat_pkg\" beat rust_beat_pkg::Beat\n"
            ),
            "{body}"
        );
        assert!(!body.contains("# rust_beat_pkg"), "not a subdir: {body}");
        assert!(
            body.contains("\"src/rust_own_pkg\"   # rust_own_pkg"),
            "{body}"
        );
        assert!(!body.contains("rust_own_pkg::Own"), "explicit wins: {body}");
    }
}

#[cfg(test)]
mod interface_search_path_tests {
    //! Issue 3141 -- what a generated CMakeLists names as the interface
    //! search path. One root renders TODAY's text byte for byte.
    use super::*;

    /// The text every generated root carried before issue 3141, pinned.
    const ONE_ROOT: &str = "# The workspace's own interface packages. Prepended, so an\n\
# entry the caller already exported keeps its precedence.\n\
get_filename_component(_nros_ws_src \"../../src\" ABSOLUTE)\n\
if(EXISTS \"${_nros_ws_src}\")\n\
\x20   if(DEFINED ENV{NROS_INTERFACE_SEARCH_PATH})\n\
\x20       set(NROS_INTERFACE_SEARCH_PATH\n\
\x20           \"${_nros_ws_src};$ENV{NROS_INTERFACE_SEARCH_PATH}\")\n\
\x20   else()\n\
\x20       set(NROS_INTERFACE_SEARCH_PATH \"${_nros_ws_src}\")\n\
\x20   endif()\n\
endif()\n\n";

    #[test]
    fn one_root_renders_the_text_it_always_did() {
        assert_eq!(interface_search_path_cmake(&["../../src"]), ONE_ROOT);
    }

    #[test]
    fn several_roots_render_one_component_each_ahead_of_the_exported_value() {
        let text = interface_search_path_cmake(&["../../src", "../../extra"]);
        assert_eq!(
            text,
            "# The workspace's own interface packages. Prepended, so an\n\
# entry the caller already exported keeps its precedence.\n\
get_filename_component(_nros_ws_src \"../../src\" ABSOLUTE)\n\
get_filename_component(_nros_ws_src_1 \"../../extra\" ABSOLUTE)\n\
if(DEFINED ENV{NROS_INTERFACE_SEARCH_PATH})\n\
\x20   set(NROS_INTERFACE_SEARCH_PATH\n\
\x20       \"${_nros_ws_src};${_nros_ws_src_1};$ENV{NROS_INTERFACE_SEARCH_PATH}\")\n\
else()\n\
\x20   set(NROS_INTERFACE_SEARCH_PATH \"${_nros_ws_src};${_nros_ws_src_1}\")\n\
endif()\n\n"
        );
    }

    fn msg_ws() -> tempfile::TempDir {
        let td = tempfile::tempdir().unwrap();
        crate::cmd::ws::interface_search_roots_test_pkg(
            &td.path().join("src/top_msgs"),
            "top_msgs",
            true,
        );
        td
    }

    #[test]
    fn a_workspace_with_one_root_names_src_alone() {
        let td = msg_ws();
        let ws = td.path();
        let from = ws.join("build/posix-zenoh");
        let rel = interface_roots_rel(&from, ws, &[], &ws.join("src")).unwrap();
        assert_eq!(rel, ["../../src"]);
        assert_eq!(interface_search_path_cmake(&rel), ONE_ROOT);
    }

    /// A message package under a `package_paths` root, and one under a
    /// `--base-paths` root, are on the generated search path with nothing
    /// exported.
    #[test]
    fn package_paths_and_base_paths_roots_reach_the_generated_text() {
        let td = msg_ws();
        let ws = td.path();
        let pkg = crate::cmd::ws::interface_search_roots_test_pkg;
        pkg(&ws.join("extra/x_msgs"), "x_msgs", true);
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        let from = ws.join("build/posix-zenoh");
        let rel = interface_roots_rel(&from, ws, &[], &ws.join("src")).unwrap();
        assert_eq!(rel, ["../../src", "../../extra"]);
        let text = interface_search_path_cmake(&rel);
        assert!(
            text.contains("get_filename_component(_nros_ws_src_1 \"../../extra\" ABSOLUTE)"),
            "{text}"
        );

        let other = ws.join("vendor");
        pkg(&other.join("v_msgs"), "v_msgs", true);
        let rel =
            interface_roots_rel(&from, ws, std::slice::from_ref(&other), &ws.join("src")).unwrap();
        assert_eq!(rel, ["../../src", "../../vendor"]);
    }
}
