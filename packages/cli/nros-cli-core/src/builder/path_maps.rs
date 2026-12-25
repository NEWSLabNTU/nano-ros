//! GitHub #7713 — the prefix maps that keep host paths out of an image.
//!
//! A firmware image carries the absolute paths of the files it was compiled
//! from in its LOADED bytes: Rust panic `Location`s and C `__FILE__`. Measured
//! on a two-node zenoh image: the nano-ros source tree, every crate under
//! `$CARGO_HOME/registry/src/index.crates.io-*/`, and the store's `sources/`
//! trees the C builds compile. So the same image built on two hosts differs,
//! and every image names the host that built it.
//!
//! This module is the ONE place that decides which host prefix becomes which
//! stable name (GL-0140); every road only carries what [`PathMaps`] renders:
//!
//! | host prefix | stable name |
//! | --- | --- |
//! | `$CARGO_HOME/registry/src` | [`CARGO_REGISTRY`] |
//! | `$CARGO_HOME/git/checkouts` | [`CARGO_GIT`] |
//! | the store's `sources/` | [`STORE_SOURCES`] |
//! | the nano-ros source tree | [`NANO_ROS`] (the name `cmake/NanoRosStackFloor.cmake` already used) |
//! | the west workspace a Zephyr image builds against | [`ZEPHYR_WORKSPACE`] |
//! | the user's workspace | [`WORKSPACE`] (what the cargo road's issue 2322 remap already did) |
//!
//! Rust takes `--remap-path-prefix=<p>=<name>`. C takes
//! `-fmacro-prefix-map=<p>=<name>` and NOT `-ffile-prefix-map`: only
//! `__FILE__` reaches the loaded bytes, and the stack-floor walk reads the
//! `.su` and DWARF paths as the compiler wrote them (the same rule, and the
//! same reason, as `_nros_stack_floor_path_map`).
//!
//! ORDER MATTERS. rustc applies the LAST `--remap-path-prefix` that matches a
//! path, and GCC the last `-f*-prefix-map` given (Clang the longest), so the
//! maps are ordered by prefix length, shortest first: a more specific prefix
//! wins over the one it sits inside. A workspace inside the nano-ros tree
//! (`examples/workspaces/*`) therefore maps its own files to `.` and the rest
//! of the tree to `/nano-ros`. Two roots naming the SAME directory keep the
//! more specific role (the workspace over the tree it is).
//!
//! Each root is mapped as given AND as its realpath when the two differ, as
//! the stack-floor map does: a compiler records whichever spelling reached it.

use std::path::{Path, PathBuf};

/// The stable name of the nano-ros source tree.
pub const NANO_ROS: &str = "/nano-ros";
/// The stable name of the user's workspace.
pub const WORKSPACE: &str = ".";
/// The stable name of the store's provisioned `sources/` trees.
pub const STORE_SOURCES: &str = "/nros-sources";
/// The stable name of cargo's registry sources.
pub const CARGO_REGISTRY: &str = "/cargo/registry/src";
/// The stable name of cargo's git checkouts.
pub const CARGO_GIT: &str = "/cargo/git/checkouts";
/// The stable name of the west workspace a Zephyr image builds against (the
/// directory holding `zephyr/` and `modules/`): zephyr-lang-rust's crates
/// are compiled from its `modules/lang/rust/`.
pub const ZEPHYR_WORKSPACE: &str = "/zephyr-workspace";

/// One prefix map: a host path and the stable name it becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMap {
    pub from: String,
    pub to: &'static str,
}

impl PathMap {
    /// `<from>=<to>`, the form every flag spells.
    #[must_use]
    pub fn pair(&self) -> String {
        format!("{}={}", self.from, self.to)
    }

    /// Whether the map survives a space- or `;`-separated carrier (RUSTFLAGS,
    /// CFLAGS, a CMake list). A path holding a space would be split into two
    /// flags there, so such a path gets no map on those carriers and keeps the
    /// old behaviour, which is correct, just host-dependent.
    fn splits_safely(&self) -> bool {
        !self.from.contains([' ', '\t', '\n', ';'])
    }
}

/// The host roots an image build compiles from.
#[derive(Debug, Clone, Default)]
pub struct PathMapRoots {
    /// The nano-ros source tree (a checkout or an installed SDK root).
    pub nano_ros: Option<PathBuf>,
    /// The user's workspace (a single-package leaf is its own).
    pub workspace: Option<PathBuf>,
    /// The store's `sources/` directory.
    pub store_sources: Option<PathBuf>,
    /// `$CARGO_HOME`.
    pub cargo_home: Option<PathBuf>,
    /// The west workspace of a Zephyr image (the parent of `ZEPHYR_BASE`);
    /// `None` on every other road.
    pub zephyr_workspace: Option<PathBuf>,
}

impl PathMapRoots {
    /// The roots of a build of `workspace` against `nano_ros`, with the store
    /// and `$CARGO_HOME` this process resolves (`env` reads its environment).
    pub fn for_build(
        nano_ros: Option<&Path>,
        workspace: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Self {
        Self {
            nano_ros: nano_ros.map(Path::to_path_buf),
            workspace: workspace.map(Path::to_path_buf),
            store_sources: Some(crate::orchestration::store::root().join("sources")),
            cargo_home: cargo_home(env),
            zephyr_workspace: None,
        }
    }
}

/// `$CARGO_HOME`, else `$HOME/.cargo`: where cargo itself puts its registry.
pub fn cargo_home(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |k: &str| env(k).filter(|v| !v.trim().is_empty());
    set("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|h| PathBuf::from(h).join(".cargo")))
}

/// An image build's prefix maps, ordered (see the module docs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMaps {
    maps: Vec<PathMap>,
}

impl PathMaps {
    /// The maps for `roots`. A root that is absent or not absolute maps nothing.
    #[must_use]
    pub fn new(roots: &PathMapRoots) -> Self {
        // Lowest role first: on a tie (two roots naming one directory) the
        // later role replaces the earlier.
        let cargo = roots.cargo_home.as_deref();
        let roles: [(Option<PathBuf>, &'static str); 6] = [
            (
                // Cargo's own tree of extracted registry crates, not a root.
                // source-root: build-output
                cargo.map(|c| c.join("registry").join("src")),
                CARGO_REGISTRY,
            ),
            (cargo.map(|c| c.join("git").join("checkouts")), CARGO_GIT),
            (roots.store_sources.clone(), STORE_SOURCES),
            // Below the tree and the workspace: a west workspace that IS one
            // of them (a project's own) keeps that role.
            (roots.zephyr_workspace.clone(), ZEPHYR_WORKSPACE),
            (roots.nano_ros.clone(), NANO_ROS),
            (roots.workspace.clone(), WORKSPACE),
        ];
        let mut maps: Vec<PathMap> = Vec::new();
        for (root, to) in roles {
            let Some(root) = root.filter(|r| r.is_absolute()) else {
                continue;
            };
            let real = std::fs::canonicalize(&root).ok();
            for p in std::iter::once(root).chain(real) {
                let from = p.display().to_string();
                let from = from.trim_end_matches('/').to_string();
                if from.is_empty() {
                    continue;
                }
                maps.retain(|m| m.from != from);
                maps.push(PathMap { from, to });
            }
        }
        // Shortest prefix first, so the more specific map comes LAST and wins.
        // Stable, so equal lengths keep their role order.
        maps.sort_by_key(|m| m.from.len());
        Self { maps }
    }

    /// The maps for a build of `workspace` against `nano_ros`, from this
    /// process's environment.
    #[must_use]
    pub fn for_build(nano_ros: Option<&Path>, workspace: Option<&Path>) -> Self {
        Self::new(&PathMapRoots::for_build(nano_ros, workspace, &|k| {
            std::env::var(k).ok()
        }))
    }

    /// [`PathMaps::for_build`] for a west image built against `zephyr_base`:
    /// its parent, the west workspace, is mapped too.
    #[must_use]
    pub fn for_west_build(
        nano_ros: Option<&Path>,
        workspace: Option<&Path>,
        zephyr_base: Option<&Path>,
    ) -> Self {
        let mut roots = PathMapRoots::for_build(nano_ros, workspace, &|k| std::env::var(k).ok());
        roots.zephyr_workspace = zephyr_base.and_then(zephyr_workspace_of);
        Self::new(&roots)
    }

    #[must_use]
    pub fn maps(&self) -> &[PathMap] {
        &self.maps
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    /// Every map as a rustc flag, one argument each. For an argument LIST
    /// (a TOML array), which a space cannot split.
    #[must_use]
    pub fn rust_flags(&self) -> Vec<String> {
        self.maps
            .iter()
            .map(|m| format!("--remap-path-prefix={}", m.pair()))
            .collect()
    }

    /// The C flags, for a space-separated carrier (CFLAGS): a path holding a
    /// space is left out (see [`PathMap`]).
    #[must_use]
    pub fn c_flags(&self) -> Vec<String> {
        self.maps
            .iter()
            .filter(|m| m.splits_safely())
            .map(|m| format!("-fmacro-prefix-map={}", m.pair()))
            .collect()
    }

    /// The cargo `--config` value that hands rustc every map, under
    /// `target.'cfg(all())'`, which cargo JOINS with a board's
    /// `target.<triple>.rustflags` (`build.rustflags` would be ignored beside
    /// those). On the command line, never in `nros-cargo.toml`: a generated
    /// file carries no absolute path (`builder::paths`).
    #[must_use]
    pub fn cargo_rustflags_config(&self) -> String {
        let flags: Vec<String> = self
            .rust_flags()
            .into_iter()
            .map(|f| toml::Value::String(f).to_string())
            .collect();
        format!("target.'cfg(all())'.rustflags=[{}]", flags.join(", "))
    }

    /// The `-D` the cmake and west roads receive the maps in, read by
    /// `_nros_stack_floor_path_map` (`cmake/NanoRosStackFloor.cmake`): a CMake list of
    /// `<from>=<to>` pairs, in order. `cmake/NanoRosStackFloor.cmake` turns
    /// each into its Rust and C flag and decides nothing else. A path holding
    /// a space or `;` is left out (both carriers there split on them).
    #[must_use]
    pub fn cmake_define(&self) -> String {
        let pairs: Vec<String> = self
            .maps
            .iter()
            .filter(|m| m.splits_safely())
            .map(PathMap::pair)
            .collect();
        format!("-DNROS_PATH_MAPS={}", pairs.join(";"))
    }

    /// The cc-rs carrier: `CFLAGS_<triple>` and `CXXFLAGS_<triple>`, the
    /// variables cc-rs reads FIRST (issue 2692's carrier), each the value the
    /// build would otherwise have read followed by the C maps. `base` answers
    /// that value for a key. Empty when no C map survives.
    #[must_use]
    pub fn cc_rows(
        &self,
        triple: &str,
        base: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<(String, String)> {
        let flags = self.c_flags().join(" ");
        if flags.is_empty() {
            return Vec::new();
        }
        ["CFLAGS", "CXXFLAGS"]
            .iter()
            .map(|kind| {
                let key = cc_key(kind, triple);
                let value = match base(&key).filter(|v| !v.trim().is_empty()) {
                    Some(b) => format!("{} {flags}", b.trim()),
                    None => flags.clone(),
                };
                (key, value)
            })
            .collect()
    }
}

/// The west workspace a resolved `ZEPHYR_BASE` sits in: its parent, the
/// directory holding `zephyr/` beside `modules/`.
#[must_use]
pub fn zephyr_workspace_of(zephyr_base: &Path) -> Option<PathBuf> {
    zephyr_base
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// cc-rs's target-scoped variable for `kind` (`CFLAGS`, `CXXFLAGS`).
#[must_use]
pub fn cc_key(kind: &str, triple: &str) -> String {
    format!("{kind}_{}", triple.replace(['-', '.'], "_"))
}

/// Merge the C maps into a cmake-road image-env file's FORCED arch rows
/// (issue 2692, `cmd::leaf_system::write_image_env`). A forced row beats the
/// `CFLAGS` / `CFLAGS_<triple>` the cmake road's Corrosion environment sets,
/// so without this a cc-rs compile of a board with an arch profile got none of
/// the maps. Only rows already there are changed: with no forced row, the
/// environment carrier (`NanoRosStackFloor.cmake`) reaches cc-rs itself.
pub fn merge_into_forced_cc_rows(
    maps: &PathMaps,
    forced: &mut std::collections::BTreeMap<String, String>,
) {
    let flags = maps.c_flags().join(" ");
    if flags.is_empty() {
        return;
    }
    for (k, v) in forced.iter_mut() {
        if k.starts_with("CFLAGS_") || k.starts_with("CXXFLAGS_") {
            *v = format!("{} {flags}", v.trim());
        }
    }
}

/// Arm one cargo command's C compiles (cc-rs) with the maps.
///
/// Each of `CFLAGS_<triple>` / `CXXFLAGS_<triple>` is restated on the command
/// line as a forced `[env]` row (`--config env.<k>.value=…` and
/// `--config env.<k>.force=true`; cargo refuses an inline table there): the
/// value cc-rs would have read, then the maps. cc-rs reads the FIRST of
/// `<KIND>_<triple_>`, `<KIND>_<triple>`, `TARGET_<KIND>`, `<KIND>` that is
/// set, and each is set as cargo sets it: a forced settings row (the arch
/// profile, which merged the caller's value in), else the command's own or
/// the caller's environment, else an unforced settings row (a board's
/// `CFLAGS_<triple>`). A later `--config` merges over the file's row, so
/// nothing is shadowed: the arch flags, a board's row and a user's CFLAGS
/// all stay, the maps after them. The stack-floor step that runs after this
/// reads the restated row and adds its own flags after it
/// (`handoff::forced_config_env`).
///
/// It can only keep what it can read: a `--config` file written by a step
/// that runs later (the NuttX kernel export) must not reach here; the caller
/// skips such a command.
pub fn arm_cargo_cc(
    hand: &mut super::handoff::Handoff,
    triple: &str,
    maps: &PathMaps,
    env: &dyn Fn(&str) -> Option<String>,
) {
    let nonempty = |v: Option<String>| v.filter(|x| !x.trim().is_empty());
    let effective = |v: &str| {
        nonempty(super::handoff::forced_config_env(hand, v))
            .or_else(|| {
                nonempty(
                    hand.env
                        .iter()
                        .find(|(k, _)| k == v)
                        .map(|(_, x)| x.to_string_lossy().into_owned()),
                )
            })
            .or_else(|| nonempty(env(v)))
            .or_else(|| nonempty(super::handoff::config_env_row(hand, v).map(|(x, _)| x)))
    };
    let base = |key: &str| {
        let kind = key.split('_').next().unwrap_or(key);
        [
            key.to_string(),
            format!("{kind}_{triple}"),
            format!("TARGET_{kind}"),
            kind.to_string(),
        ]
        .iter()
        .find_map(|v| effective(v))
    };
    let rows = maps.cc_rows(triple, &base);
    for (k, v) in rows {
        hand.args.push("--config".into());
        hand.args
            .push(format!("env.{k}.value={}", toml_edit::Value::from(v)).into());
        hand.args.push("--config".into());
        hand.args.push(format!("env.{k}.force=true").into());
    }
}

/// Push `define` onto a west command's CMake arguments (after `--`).
pub fn push_west_define(hand: &mut super::handoff::Handoff, define: String) {
    if !hand.args.iter().any(|a| a == "--") {
        hand.args.push("--".into());
    }
    hand.args.push(define.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(nano: &str, ws: &str) -> PathMapRoots {
        PathMapRoots {
            nano_ros: Some(nano.into()),
            workspace: Some(ws.into()),
            store_sources: Some("/hosts/u/.nros/sources".into()),
            cargo_home: Some("/hosts/u/.cargo".into()),
            zephyr_workspace: None,
        }
    }

    /// A west image maps its Zephyr workspace, where zephyr-lang-rust's
    /// crates live; a CI workspace inside the nano-ros tree still wins for
    /// its own files, and one that IS the user's workspace stays `.`.
    #[test]
    fn a_west_image_maps_its_zephyr_workspace() {
        assert_eq!(
            zephyr_workspace_of(Path::new("/hosts/u/.nros/workspaces/zephyr/3.7/zephyr")),
            Some(PathBuf::from("/hosts/u/.nros/workspaces/zephyr/3.7"))
        );
        let mut r = roots("/no/such/repo", "/no/such/ws");
        r.zephyr_workspace = Some("/hosts/u/.nros/workspaces/zephyr/3.7".into());
        let p = pairs(&PathMaps::new(&r));
        assert!(
            p.contains(&"/hosts/u/.nros/workspaces/zephyr/3.7=/zephyr-workspace".into()),
            "{p:?}"
        );
        let mut r = roots("/no/such/repo", "/no/such/ws");
        r.zephyr_workspace = Some("/no/such/repo/zephyr-workspace".into());
        let p = pairs(&PathMaps::new(&r));
        assert_eq!(
            p.last().map(String::as_str),
            Some("/no/such/repo/zephyr-workspace=/zephyr-workspace"),
            "{p:?}"
        );
        let mut r = roots("/no/such/repo", "/no/such/ws");
        r.zephyr_workspace = Some("/no/such/ws".into());
        let p = pairs(&PathMaps::new(&r));
        assert!(p.contains(&"/no/such/ws=.".into()), "{p:?}");
        assert!(
            !p.iter().any(|x| x.ends_with("=/zephyr-workspace")),
            "{p:?}"
        );
    }

    fn pairs(m: &PathMaps) -> Vec<String> {
        m.maps().iter().map(PathMap::pair).collect()
    }

    /// The more specific prefix comes last, because rustc and GCC apply the
    /// last match: a workspace inside the nano-ros tree maps its own files to
    /// `.` and the rest of the tree to `/nano-ros`.
    #[test]
    fn a_workspace_inside_the_tree_wins_for_its_files() {
        let m = PathMaps::new(&roots(
            "/no/such/repo",
            "/no/such/repo/examples/workspaces/rust",
        ));
        let p = pairs(&m);
        let tree = p
            .iter()
            .position(|x| x == "/no/such/repo=/nano-ros")
            .unwrap();
        let ws = p
            .iter()
            .position(|x| x == "/no/such/repo/examples/workspaces/rust=.")
            .unwrap();
        assert!(tree < ws, "{p:?}");
        let lens: Vec<usize> = m.maps().iter().map(|x| x.from.len()).collect();
        assert!(lens.windows(2).all(|w| w[0] <= w[1]), "{p:?}");
        assert!(p.contains(&"/hosts/u/.cargo/registry/src=/cargo/registry/src".into()));
        assert!(p.contains(&"/hosts/u/.cargo/git/checkouts=/cargo/git/checkouts".into()));
        assert!(p.contains(&"/hosts/u/.nros/sources=/nros-sources".into()));
    }

    /// A root that IS another keeps the more specific role, once.
    #[test]
    fn one_directory_maps_once_to_the_workspace() {
        let m = PathMaps::new(&roots("/no/such/repo", "/no/such/repo"));
        let p = pairs(&m);
        assert!(p.contains(&"/no/such/repo=.".into()), "{p:?}");
        assert!(!p.iter().any(|x| x.ends_with("=/nano-ros")), "{p:?}");
    }

    /// A symlinked root maps both spellings, the realpath included.
    #[test]
    fn a_symlinked_root_maps_its_realpath_too() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let m = PathMaps::new(&PathMapRoots {
            nano_ros: Some(link.clone()),
            ..Default::default()
        });
        let real = std::fs::canonicalize(&real).unwrap();
        assert_eq!(
            pairs(&m),
            if link.display().to_string().len() <= real.display().to_string().len() {
                vec![
                    format!("{}=/nano-ros", link.display()),
                    format!("{}=/nano-ros", real.display()),
                ]
            } else {
                vec![
                    format!("{}=/nano-ros", real.display()),
                    format!("{}=/nano-ros", link.display()),
                ]
            }
        );
    }

    /// A path holding a space is mapped where the carrier is a list (rustc
    /// flags in a TOML array) and left out where it is space-separated.
    #[test]
    fn a_path_with_a_space_is_left_out_of_split_carriers() {
        let m = PathMaps::new(&PathMapRoots {
            nano_ros: Some("/no/such/repo".into()),
            workspace: Some("/w/a b/sensor_ws".into()),
            ..Default::default()
        });
        assert_eq!(
            m.rust_flags(),
            vec![
                "--remap-path-prefix=/no/such/repo=/nano-ros",
                "--remap-path-prefix=/w/a b/sensor_ws=.",
            ]
        );
        assert_eq!(
            m.c_flags(),
            vec!["-fmacro-prefix-map=/no/such/repo=/nano-ros"]
        );
        assert_eq!(m.cmake_define(), "-DNROS_PATH_MAPS=/no/such/repo=/nano-ros");
    }

    /// Issue 2322's remap rides as one cargo `--config` value: a TOML array
    /// under `target.'cfg(all())'`, which cargo joins with a board's
    /// `target.<triple>.rustflags`; spaces survive inside it.
    #[test]
    fn the_rust_maps_are_one_joined_target_rustflags_value() {
        let m = PathMaps::new(&PathMapRoots {
            nano_ros: Some("/no/such/repo".into()),
            workspace: Some("/w/a b/sensor_ws".into()),
            ..Default::default()
        });
        let v = m.cargo_rustflags_config();
        assert_eq!(
            v,
            "target.'cfg(all())'.rustflags=[\"--remap-path-prefix=/no/such/repo=/nano-ros\", \
             \"--remap-path-prefix=/w/a b/sensor_ws=.\"]"
        );
        let doc: toml_edit::DocumentMut = v.parse().unwrap();
        let arr = doc["target"]["cfg(all())"]["rustflags"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
    }

    #[test]
    fn cargo_home_falls_back_to_home() {
        let env = |k: &str| (k == "HOME").then(|| "/hosts/u".to_string());
        assert_eq!(cargo_home(&env), Some(PathBuf::from("/hosts/u/.cargo")));
        let env = |k: &str| match k {
            "CARGO_HOME" => Some("/opt/cargo".to_string()),
            "HOME" => Some("/hosts/u".to_string()),
            _ => None,
        };
        assert_eq!(cargo_home(&env), Some(PathBuf::from("/opt/cargo")));
        assert_eq!(cargo_home(&|_| None), None);
    }

    /// The cargo road's C carrier: the forced arch row stays first, a user's
    /// CFLAGS is kept when no row forces it, and the maps come after.
    #[test]
    fn the_cc_rows_keep_the_arch_flags_and_a_users_cflags() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("s.toml"),
            "[env]\nCFLAGS_thumbv7m_none_eabi = { value = \"-mcpu=cortex-m3 -mthumb\", force = true }\n",
        )
        .unwrap();
        let m = PathMaps::new(&PathMapRoots {
            nano_ros: Some("/no/such/repo".into()),
            ..Default::default()
        });
        let mut h = super::super::handoff::Handoff::new("cargo", ["build", "--config", "s.toml"]);
        h.cwd = Some(dir.path().to_path_buf());
        let env = |k: &str| (k == "CFLAGS").then(|| "-DUSER=1".to_string());
        arm_cargo_cc(&mut h, "thumbv7m-none-eabi", &m, &env);
        let args: Vec<String> = h
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.contains(
                &"env.CFLAGS_thumbv7m_none_eabi.value=\"-mcpu=cortex-m3 -mthumb \
              -fmacro-prefix-map=/no/such/repo=/nano-ros\""
                    .to_string()
            )
        );
        assert!(args.contains(&"env.CFLAGS_thumbv7m_none_eabi.force=true".to_string()));
        // CXXFLAGS has no forced row: the user's CFLAGS chain does not apply
        // to it, so it is the maps alone.
        assert!(args.contains(
            &"env.CXXFLAGS_thumbv7m_none_eabi.value=\"-fmacro-prefix-map=/no/such/repo=/nano-ros\""
                .to_string()
        ));
        // The restated row is what a later reader (the stack-floor walk) sees.
        assert_eq!(
            super::super::handoff::forced_config_env(&h, "CFLAGS_thumbv7m_none_eabi").as_deref(),
            Some("-mcpu=cortex-m3 -mthumb -fmacro-prefix-map=/no/such/repo=/nano-ros")
        );

        // An unforced board row for the exact key outranks a caller's plain
        // CFLAGS (cc-rs reads the target-scoped one first), so it is kept.
        std::fs::write(
            dir.path().join("b.toml"),
            "[env]\nCFLAGS_thumbv7m_none_eabi = \"--target=x\"\nTARGET_CXXFLAGS = \"-tx\"\n",
        )
        .unwrap();
        let mut h = super::super::handoff::Handoff::new("cargo", ["build", "--config", "b.toml"]);
        h.cwd = Some(dir.path().to_path_buf());
        arm_cargo_cc(&mut h, "thumbv7m-none-eabi", &m, &env);
        assert_eq!(
            super::super::handoff::forced_config_env(&h, "CFLAGS_thumbv7m_none_eabi").as_deref(),
            Some("--target=x -fmacro-prefix-map=/no/such/repo=/nano-ros")
        );
        assert_eq!(
            super::super::handoff::forced_config_env(&h, "CXXFLAGS_thumbv7m_none_eabi").as_deref(),
            Some("-tx -fmacro-prefix-map=/no/such/repo=/nano-ros")
        );

        // No forced row: the caller's CFLAGS (the last of cc-rs's chain) stays first.
        let mut h = super::super::handoff::Handoff::new("cargo", ["build"]);
        arm_cargo_cc(&mut h, "thumbv7m-none-eabi", &m, &env);
        assert_eq!(
            super::super::handoff::forced_config_env(&h, "CFLAGS_thumbv7m_none_eabi").as_deref(),
            Some("-DUSER=1 -fmacro-prefix-map=/no/such/repo=/nano-ros")
        );
    }

    #[test]
    fn the_forced_image_env_rows_get_the_maps() {
        let m = PathMaps::new(&PathMapRoots {
            nano_ros: Some("/no/such/repo".into()),
            ..Default::default()
        });
        let mut rows: std::collections::BTreeMap<String, String> = [
            ("CFLAGS_x".to_string(), "-mcpu=a".to_string()),
            ("CXXFLAGS_x".to_string(), "-mcpu=a".to_string()),
            ("NROS_OTHER".to_string(), "v".to_string()),
        ]
        .into();
        merge_into_forced_cc_rows(&m, &mut rows);
        assert_eq!(
            rows["CFLAGS_x"],
            "-mcpu=a -fmacro-prefix-map=/no/such/repo=/nano-ros"
        );
        assert_eq!(
            rows["CXXFLAGS_x"],
            "-mcpu=a -fmacro-prefix-map=/no/such/repo=/nano-ros"
        );
        assert_eq!(rows["NROS_OTHER"], "v");
    }

    #[test]
    fn a_west_define_goes_after_the_separator() {
        let mut h = super::super::handoff::Handoff::new("west", ["build", "-b", "x"]);
        push_west_define(&mut h, "-DA=1".into());
        push_west_define(&mut h, "-DB=2".into());
        let args: Vec<String> = h
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["build", "-b", "x", "--", "-DA=1", "-DB=2"]);
    }
}
