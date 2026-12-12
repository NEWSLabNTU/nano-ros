//! Phase 187.1 — the SDK package index that `nros setup` reads.
//!
//! `nros-sdk-index.toml` is the versioned manifest of host toolchains/tools.
//! Each `[tool.*]` carries a per-host prebuilt `dist` (GitHub Release asset URL,
//! sha256) **and** a `[tool.*.source]` recipe used when no `dist` matches the
//! host — both install into the same `$NROS_HOME/sdk/<tool>/<version>/` prefix.
//! `[source.*]` packages build with the app (target-compiled, never prebuilt);
//! `[gated.*]` are license-gated (never fetched/built — instruct + env check).
//!
//! This module is the format + loader (the rest of `nros setup` — board
//! resolution, fetch/cache, the CI release gate — is Phase 187.2–187.5). See
//! `docs/design/0014-nros-setup-toolchain-management.md`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, bail};
use serde::{Deserialize, Serialize};

/// `[provided.<name>]` (RFC-0144 D3): a directory nobody can provision, which
/// a build that needs it locates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvidedResource {
    /// The environment variable that states it.
    pub env: String,
    /// What it is, for the person who has to supply it.
    pub description: String,
}

impl ProvidedResource {
    /// The row the locate ladder walks.
    #[must_use]
    pub fn locate_row(&self, name: &str) -> nros_build_paths::locate::Row {
        nros_build_paths::locate::Row {
            name: name.to_string(),
            env: Some(self.env.clone()),
            provided: true,
            ..Default::default()
        }
    }
}

/// The whole `nros-sdk-index.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SdkIndex {
    /// Prebuilt host tools (qemu, cross-gcc, zenohd, …), keyed by tool name.
    #[serde(default)]
    pub tool: BTreeMap<String, ToolPackage>,
    /// `[retired.<name>]` -- a `[tool.*]` row deleted on purpose (issue 2716).
    ///
    /// The store keeps every directory it was ever given, so a retired tool's
    /// `~/.nros/sdk/<name>/` outlives its row. This is what lets a doctor say
    /// "retired, and why" for such a directory instead of "unknown".
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: BTreeMap<String, RetiredTool>,
    /// Source packages built with the app (kernels, small C libs), by name.
    #[serde(default)]
    pub source: BTreeMap<String, SourcePackage>,
    /// License-gated packages (never hosted/built), by name.
    #[serde(default)]
    pub gated: BTreeMap<String, GatedPackage>,
    /// `[provided.<name>]` -- a resource only the user can state, such as a
    /// vendor SDK's sysroot (RFC-0144 D3). Located through the one ladder with
    /// no store or checkout rung: arg > env > project `[sources]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provided: BTreeMap<String, ProvidedResource>,
    /// RMW → host package set (Phase 191.6.a). The RMW axis is orthogonal to the
    /// board/platform axis: a board lists only its platform/toolchain packages,
    /// the chosen RMW contributes its host daemon/tool (`zenohd` / `xrce-agent`
    /// / `cyclonedds`). `nros setup <board> --rmw <name>` resolves
    /// `board.packages ∪ rmw.packages` — no `board×rmw` pair enumeration.
    #[serde(default)]
    pub rmw: BTreeMap<String, RmwEntry>,
    /// Board → required package set (Phase 191.1). The board→toolchain SSOT that
    /// ships with the index — replaces board-name keyword guessing in
    /// `resolve_packages`. Keyed by the canonical board id the user passes to
    /// `nros setup <board>`.
    #[serde(default)]
    pub board: BTreeMap<String, BoardEntry>,
    /// `<build_type>` → the host tools that BUILDER shells out to
    /// (RFC-0062 amendment 4, phase-435 W2).
    ///
    /// Consulted only where `Resolution::SelfBuildtool` cannot answer. That rung
    /// rests on "if that builder is building it, the buildtool is present",
    /// which phase-431 makes false for the nano-ros build types: once `nros`
    /// ships prebuilt, a user holds the builder and may have neither `cargo` nor
    /// `cmake` — and `nros_cargo`/`nros_cmake` are 375 of 406 packages.
    ///
    /// A build type with no row declares no host tool, which is not an error:
    /// `ament_cmake` is served by an ambient ROS, and `ament_cargo` by this
    /// repo's own colcon extension. Amendment 3 rejected inventing index rows
    /// for those as fiction — no apt package provides them — and this field does
    /// not reopen it: every name here is a real `[prereq.*]` key.
    #[serde(default)]
    pub build_type: BTreeMap<String, BuildTypeEntry>,
    /// Named source groupings not tied to a single board/rmw (Phase 197.2) —
    /// e.g. `[reference.px4]`. Consumed by `tools/setup.sh --with-reference`,
    /// NOT by `nros setup`.
    #[serde(default)]
    pub reference: BTreeMap<String, ReferenceEntry>,
    /// #0390 — the `[source.*]` the REPO's OWN build stage needs, as a UNION
    /// (distinct from the per-board/per-rmw `build_sources`, which cover building
    /// an APP for one target). `just test` links every RMW's `-sys` crate, and
    /// `build-test-fixtures` resolves graphs that path-dep platform sources
    /// (`px4-rs`) even for a native component — so the contributor
    /// build needs this whole set regardless of which board/rmw was provisioned.
    /// `nros setup --build-sources` provisions them; `--build-sources --check` is
    /// the preflight `just test` / `build-test-fixtures` run before building.
    #[serde(default)]
    pub build_sources: Vec<String>,
    /// phase-327 W1 (RFC-0062) — OS packages by ABSTRACT key, mapped per
    /// package manager. The class `apt-packages` + every module's ad-hoc
    /// prereq probe moves into. `nros setup --system` composes the detected
    /// manager's install command and PRINTS it (`--sudo` to run);
    /// `--system --check` runs the probes (the doctor surface).
    #[serde(default)]
    pub system: BTreeMap<String, SystemDep>,
    /// `[prereq.<key>]` — the prerequisite namespace (RFC-0062, amended
    /// 2026-08-29). Supersedes `[system.*]`, which parses as an alias for
    /// `provider = "system"`. Read the two through [`SdkIndex::prereqs`],
    /// never directly, so a consumer cannot see only half the table.
    #[serde(default)]
    pub prereq: BTreeMap<String, PrereqDep>,
    /// phase-327 W1 — the Rust layer (pinned toolchains, targets, cargo
    /// tools), previously living in `just workspace` recipe bodies.
    #[serde(default)]
    pub rust: RustSection,
    /// phase-327 W1 — pip-installed tools (west, colcon, …), previously
    /// scattered per module.
    #[serde(default)]
    pub python: BTreeMap<String, PythonDep>,
    /// phase-447 F1 (issue 1275) — the Zephyr MODULE set west fetches.
    ///
    /// RFC-0099 D10: the provisioner reads manifest/index files as its SSoT.
    /// For this set it did not — the module list lived only in `west.yml`'s
    /// `name-allowlist`, so `west update` fetched 2.5 GB of vendor HALs for
    /// silicon no board here targets and `--dry-run` could not price a byte of
    /// it, because the cost was in a file the provisioner never opened.
    ///
    /// The manifests are the DERIVED half now: a module is in `west.yml`'s
    /// allowlist iff its `lines` contains `"3.7"`, and in `west-4.4.yml`'s iff
    /// it contains `"4.4"`. `check-zephyr-module-allowlist` asserts that both
    /// ways. They stay COMMITTED rather than generated because `west init -m
    /// <url>` reads `west.yml` out of a bare clone, before any `nros` exists.
    ///
    /// Not a `[source.*]`: these are west projects in a west-shaped workspace,
    /// not submodules `nros setup` fetches. Declaring what a `west update`
    /// COSTS is a different claim from provisioning it, and D10 asks for the
    /// first.
    #[serde(default)]
    pub zephyr_module: BTreeMap<String, ZephyrModule>,
    /// phase-485 W7 (RFC-0104 D4a) — the committed west manifests, relative to
    /// the index, so `nros update --west` edits every one that lists a project
    /// without the CLI knowing their names.
    #[serde(default, skip_serializing_if = "WestSection::is_empty")]
    pub west: WestSection,
    /// phase-485 W6 (RFC-0104 D6, open question 2) — the COMPATIBILITY RANGE
    /// of each system piece a pinned piece must interoperate with. Observed and
    /// warned about, never enforced (`orchestration::system_obs`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub compat: BTreeMap<String, CompatEntry>,
}

/// `[compat.<name>]` — what to observe and the range it must fall in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompatEntry {
    /// An ament package whose `package.xml` version is observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ament: Option<String>,
    /// Or a CMake package whose `<Pkg>ConfigVersion.cmake` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmake: Option<String>,
    /// Comma-separated bounds: `>=0.1.1, <0.3`.
    pub range: String,
    /// Why the range exists, printed when an observation leaves it.
    pub why: String,
}

/// `[west]` — the west manifests this tree commits (phase-485 W7).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WestSection {
    #[serde(default)]
    pub manifests: Vec<String>,
}

impl WestSection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.manifests.is_empty()
    }
}

/// One Zephyr west module (phase-447 F1).
///
/// An entry with an empty [`lines`](Self::lines) is DECLARED BUT NOT FETCHED:
/// it records a module we deliberately do not pull and why, which is the
/// difference between this table and deleting four allowlist lines. A
/// `west update` that silently stops fetching `hal_nxp` leaves the next reader
/// to rediscover the whole question.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZephyrModule {
    /// One line of intent — what the module is for, or why it is withheld.
    #[serde(default)]
    pub why: Option<String>,
    /// The Zephyr board ids that need it. EMPTY IS MEANINGFUL: it says no
    /// board in this tree was measured to need the module, which for a module
    /// still in `lines` is a claim a reader should be able to challenge.
    #[serde(default)]
    pub needed_by: Vec<String>,
    /// Checkout size in MB, measured on a populated workspace — for ordering
    /// and for telling a user what a fresh `west update` costs. Not a download
    /// size, so a figure that drifts by a release is fine; a missing one is
    /// not, which is why `validate` requires it of a fetched module.
    #[serde(default)]
    pub approx_mb: Option<u64>,
    /// Which Zephyr manifest lines carry it (`"3.7"`, `"4.4"`). Empty = in no
    /// manifest, i.e. declared but not fetched.
    #[serde(default)]
    pub lines: Vec<String>,
}

/// The Zephyr manifest lines this repo carries, and the manifest file each
/// one's allowlist lives in. One spelling, read by [`SdkIndex::validate`] and
/// by `check-zephyr-module-allowlist`, so a new line cannot be added to the
/// index and missed by the gate.
pub const ZEPHYR_MANIFEST_LINES: &[(&str, &str)] = &[("3.7", "west.yml"), ("4.4", "west-4.4.yml")];

impl ZephyrModule {
    /// Is this module fetched by any manifest line?
    pub fn is_fetched(&self) -> bool {
        !self.lines.is_empty()
    }
}

/// phase-327 W1 (RFC-0062) — one OS package, declared by abstract key.
///
/// Per-manager mappings are explicit fields (not a flattened map) so
/// `deny_unknown_fields` keeps catching typos; adding a manager is a schema
/// change, which is the point — mappings are reviewed, not guessed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDep {
    /// One line of intent — surfaces in the composed plan so the user knows
    /// what they are installing and can prune.
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub apt: Vec<String>,
    #[serde(default)]
    pub dnf: Vec<String>,
    #[serde(default)]
    pub pacman: Vec<String>,
    #[serde(default)]
    pub brew: Vec<String>,
    /// Presence probe. Optional: an entry without one is composed into the
    /// install command but reported `unknown` by `--check`.
    #[serde(default)]
    pub check: Option<CheckProbe>,
}

/// Which mechanism installs a prerequisite.
///
/// All four already existed as separate index classes before this table did —
/// `[system.*]`, `[tool.*].dist`, `[tool.*].source` + `install`, `[source.*]`.
/// What did not exist was one NAME a consumer could write without knowing which
/// of the four answers it. `board.packages` had been doing exactly that
/// informally: its entries resolve across `[tool.*]`, `[source.*]`, `[gated.*]`
/// and `[system.*]` already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    /// An OS package, via the detected package manager. The default, so every
    /// `[system.*]` entry is a valid `[prereq.*]` entry unchanged.
    #[default]
    System,
    /// A prebuilt dist from the store — the existing `[tool.<key>].dist`.
    Sdk,
    /// Built from source into the store — `[tool.<key>].source` + `install`.
    Source,
    /// A checkout in the tree — the existing `[source.<key>]`.
    Submodule,
}

/// `[prereq.<key>]` — one prerequisite, one or more providers.
///
/// The OS-package fields are flattened in rather than nested under a
/// `[prereq.x.system]` sub-table, so an existing `[system.*]` entry is
/// byte-identical as a `[prereq.*]` entry. That is the whole migration for 25
/// of 25 current entries.
/// Who may name a `[prereq.*]` key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrereqRole {
    /// A package's CONTENT depends on it, so a `package.xml` may name it and
    /// `nros setup --workspace` can discover it. `cmake`, `clang`, a ROS
    /// package the code links.
    Package,
    /// A repo-level recipe needs it, and no package does: `doxygen` for
    /// `just docs-c`, `gnu-parallel` for the gate runner. Reached by running
    /// that recipe's scope, never by declaring a dependency.
    Workspace,
    /// Test/build INFRASTRUCTURE for a target: emulators, cross toolchains,
    /// on-chip debug probes. Comes from WHERE you deploy, not from what your
    /// code needs — `<depend>qemu-system-arm</depend>` is a category error.
    Infra,
    /// A third-party source tree this repo builds (submodule or fetched
    /// source). ROS 2 would express these as `*_vendor` packages.
    Vendor,
    /// A tool the BUILDER shells out to — `cargo`, `cmake`, `clang`. Comes from
    /// HOW you build, not from what your code needs, so a `package.xml` does not
    /// name it: `<build_type>` already does (RFC-0062 amendment 4).
    ///
    /// Distinct from `Package` because the answer to "is it missing?" differs.
    /// A content dep is missing if the host lacks it; a buildtool is usually
    /// supplied by the builder itself — `Resolution::SelfBuildtool` — and is
    /// only a host requirement where the builder does NOT provide it. That gap
    /// is what phase-431 opened: before it, holding `nros` implied having cargo,
    /// because you built the CLI from source.
    ///
    /// Amendment 3's own table already grouped 16 keys as build tooling; the
    /// vocabulary simply never gained the value, so they were filed `Package`
    /// and `nros setup --workspace` reported `cargo` as something a workspace
    /// "names", which no `package.xml` does.
    Buildtool,
    /// Not yet classified. The DEFAULT so the field can land before all 46
    /// entries carry one; `check-prereq-roles` is what forbids it staying.
    #[default]
    Unclassified,
}

/// One package manager's names for a `[prereq.*]` key — RFC-0099 D9 /
/// phase-447 D2.
///
/// Two spellings, and the flat one is unchanged:
///
/// ```toml
/// apt = ["libssl3"]                                         # every release
/// apt = { default = ["libssl3"], noble = ["libssl3t64"] }   # one override
/// ```
///
/// Why a `default` key INSIDE the table rather than `apt = [..]` beside
/// `apt.noble = [..]`: TOML cannot hold both — `apt` is either an array or a
/// table, never both — so the spelling RFC-0099 D9 sketched is unwritable
/// exactly when it is needed, which is an entry with an ordinary name AND one
/// release that renamed it (`libssl3` -> `libssl3t64` on noble).
///
/// Keyed by the MANAGER first and the release second — narrower than rosdep's
/// OS-then-version nesting on purpose: the manager is what installs, and the
/// release names are the manager's own (`VERSION_CODENAME` from
/// `/etc/os-release`, else `VERSION_ID`; see [`host_os_release`]).
///
/// An explicitly EMPTY list for a release is a real answer, and a different one
/// from "not named": it says the manager does not package this on that release
/// (`libpython3.10` on noble). The dist floor probe (phase-447 D1) reads exactly
/// that to refuse a prebuilt before downloading it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ManagerPackages {
    /// The same names on every release.
    Every(Vec<String>),
    /// Per-release names; the [`Self::DEFAULT_KEY`] entry, if any, covers every
    /// release the table does not name.
    ByRelease(BTreeMap<String, Vec<String>>),
}

impl Default for ManagerPackages {
    fn default() -> Self {
        Self::Every(Vec::new())
    }
}

impl From<Vec<String>> for ManagerPackages {
    fn from(v: Vec<String>) -> Self {
        Self::Every(v)
    }
}

impl ManagerPackages {
    /// The key a per-release table uses for "every other release".
    pub const DEFAULT_KEY: &'static str = "default";

    /// The names for a release this entry does not single out.
    #[must_use]
    pub fn every(&self) -> &[String] {
        match self {
            Self::Every(v) => v,
            Self::ByRelease(m) => m.get(Self::DEFAULT_KEY).map_or(&[], Vec::as_slice),
        }
    }

    /// The list the table names for `release` EXPLICITLY, or `None` when it
    /// does not single that release out. `Some(&[])` is "not packaged there".
    #[must_use]
    pub fn named_for(&self, release: Option<&str>) -> Option<&[String]> {
        match (self, release) {
            (Self::ByRelease(m), Some(r)) if r != Self::DEFAULT_KEY => m.get(r).map(Vec::as_slice),
            _ => None,
        }
    }

    /// The names that apply on `release`: its override, else the default.
    #[must_use]
    pub fn for_release(&self, release: Option<&str>) -> &[String] {
        self.named_for(release).unwrap_or_else(|| self.every())
    }

    /// No names under any release — the entry does not map this manager.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Every(v) => v.is_empty(),
            Self::ByRelease(m) => m.values().all(Vec::is_empty),
        }
    }

    /// Every release key a per-release table names (never `default`).
    pub fn releases(&self) -> impl Iterator<Item = &str> {
        let keys: Vec<&str> = match self {
            Self::Every(_) => Vec::new(),
            Self::ByRelease(m) => m
                .keys()
                .map(String::as_str)
                .filter(|k| *k != Self::DEFAULT_KEY)
                .collect(),
        };
        keys.into_iter()
    }
}

/// This host's OS release, in the vocabulary [`ManagerPackages`] keys on:
/// `VERSION_CODENAME` from `/etc/os-release` (`jammy`, `noble`, `bookworm`),
/// else `VERSION_ID` (Fedora's `40`); `None` where neither exists (Arch is
/// rolling and has no release to name).
#[must_use]
pub fn host_os_release() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/os-release").ok()?;
    os_release_key(&raw)
}

/// The pure half of [`host_os_release`], so the precedence has a test.
#[must_use]
pub fn os_release_key(os_release: &str) -> Option<String> {
    let field = |name: &str| {
        os_release.lines().find_map(|l| {
            l.strip_prefix(name)
                .and_then(|v| v.strip_prefix('='))
                .map(|v| v.trim().trim_matches('"').to_string())
                .filter(|v| !v.is_empty())
        })
    };
    field("VERSION_CODENAME").or_else(|| field("VERSION_ID"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrereqDep {
    #[serde(default)]
    pub why: Option<String>,
    /// WHO may name this key, and therefore how a user reaches it.
    ///
    /// RFC-0062 amendment 3. Measured before adding it: of 46 keys, exactly
    /// THREE are ever named by a `package.xml` (`cargo`, `cmake`, `nros`).
    /// The rest are provisioning facts no package's CONTENT depends on, and
    /// conflating the two is why `nros setup` cannot answer "what does MY
    /// workspace need" — it has no way to tell a dependency from a toolchain.
    #[serde(default)]
    pub role: PrereqRole,
    /// Ordered providers. Empty means "just `provider`", which defaults to
    /// `system` — so the common single-provider entry writes neither field.
    ///
    /// ORDER is preference, and whether it may become a policy-driven chain
    /// (never build from source in CI; prefer the dist offline) is deliberately
    /// still open in RFC-0062 — it interacts with RFC-0065 D14.
    #[serde(default)]
    pub providers: Vec<Provider>,
    #[serde(default)]
    pub provider: Provider,
    /// Per-manager package names — a flat list for every OS release, or a
    /// per-release table (RFC-0099 D9 / phase-447 D2). See [`ManagerPackages`].
    #[serde(default)]
    pub apt: ManagerPackages,
    #[serde(default)]
    pub dnf: ManagerPackages,
    #[serde(default)]
    pub pacman: ManagerPackages,
    #[serde(default)]
    pub brew: ManagerPackages,
    /// Every soname this entry satisfies, when it satisfies more than the one
    /// `check.sharedlib` probes — issue 0926. `libssl3` provides BOTH
    /// `libssl.so.3` and `libcrypto.so.3`; `libglib2` provides four.
    ///
    /// Exists so `check-dist-runtime-deps` can map a measured soname back to
    /// the key a `system = [..]` must name, WITHOUT keeping a soname table of
    /// its own — a second mapping beside this one is the drift that let
    /// `[tool.qemu] system = ["libslirp"]` stand while 19 sonames went
    /// undeclared. The probe stays `check.sharedlib`: one soname is enough to
    /// decide presence, and probing four would only be slower.
    #[serde(default)]
    pub provides: Vec<String>,
    /// The key in `[tool.*]` / `[source.*]` this resolves through, when the
    /// provider is not `system` and the names differ. Absent ⇒ the prereq key
    /// IS the class key.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub check: Option<CheckProbe>,
    /// The ROS package name, when this key IS one — phase-435 W3.
    ///
    /// The OS name is DERIVED from it rather than spelled: every ROS name this
    /// tree composes by hand follows bloom's rule, `ros-<distro>-<pkg _ -> ->`,
    /// with no exceptions in nine samples. The row states the ROS name once and
    /// the per-manager patterns live in one place, `ros_os_package`.
    ///
    /// Supersedes the `{ros_distro}` placeholder (issue 1128), which made the
    /// author spell the whole literal — expressible for one manager only, and
    /// repeating the derivable prefix in every row.
    ///
    /// An explicit `apt = [...]` still WINS, so a distro rename or a package
    /// split stays expressible without a migration.
    ///
    /// A string or a LIST (issue 1853). A list names packages that must move
    /// TOGETHER. bloom's Depends are unversioned, so `apt-get install
    /// ros-<distro>-rmw-zenoh-cpp` upgraded the router to 0.1.11 and left
    /// `zenoh-cpp-vendor` (the `libzenohc.so` it links) at 0.1.9. That router
    /// then exits 1 before it can log why. Naming both in one row puts both
    /// in every install command derived from it, so apt moves them as a pair.
    #[serde(default, deserialize_with = "one_or_many")]
    pub ros_package: Vec<String>,
}

/// `"x"` or `["x", "y"]`, read as a list.
fn one_or_many<'de, D>(d: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

impl PrereqDep {
    /// The providers to try, in order. Never empty: an entry that declares
    /// neither field means `system`.
    #[must_use]
    pub fn provider_chain(&self) -> Vec<Provider> {
        if self.providers.is_empty() {
            vec![self.provider]
        } else {
            self.providers.clone()
        }
    }

    /// The native package list for `manager`, **as declared** — placeholders
    /// unexpanded. For anything a user acts on, use [`Self::packages_for`].
    ///
    /// Exists for the gates, which have to read what the index SAYS. The
    /// every-release list; a per-release override is read through
    /// [`Self::manager_packages`].
    #[must_use]
    pub fn packages_declared(&self, manager: &str) -> &[String] {
        self.manager_packages(manager)
            .map_or(&[], ManagerPackages::every)
    }

    /// The whole declaration for `manager`, release overrides included.
    #[must_use]
    pub fn manager_packages(&self, manager: &str) -> Option<&ManagerPackages> {
        match manager {
            "apt" => Some(&self.apt),
            "dnf" => Some(&self.dnf),
            "pacman" => Some(&self.pacman),
            "brew" => Some(&self.brew),
            _ => None,
        }
    }

    /// The native package list for `manager`, resolved against `ctx`.
    ///
    /// Issue 1128 — a ROS package name is DISTRO-PARAMETRIC
    /// (`ros-<distro>-rmw-zenoh-cpp`) and the index could spell only one, so it
    /// pinned humble and every consumer that cared composed the name itself:
    /// `just ci provision-zenohd`, `scripts/ros/domain-bridge-repro.sh` and
    /// `docker/ros-editions/Dockerfile` each build `ros-${DISTRO}-…` by hand.
    /// Two spellings of one package that agree only when the distro is humble.
    ///
    /// phase-435 W3 replaced that with DERIVATION: a row states the ROS name in
    /// `ros_package` and the OS name follows from bloom's rule. The interim was
    /// a `{ros_distro}` placeholder (issue 1128), which still made the author
    /// spell the literal — so it could express apt alone, and repeated the
    /// derivable prefix per row. A literal list still wins where one is given.
    #[must_use]
    pub fn packages_for(&self, manager: &str, ctx: &PrereqContext) -> Vec<String> {
        // phase-447 D2 — the host's release picks an override where the entry
        // names one; every other release reads the default, so a flat list is
        // byte-for-byte the old behaviour.
        let declared = self
            .manager_packages(manager)
            .map_or(&[][..], |m| m.for_release(ctx.os_release.as_deref()));
        if !declared.is_empty() {
            // An explicit list WINS over the derivation — the escape hatch for
            // a distro rename or a split (phase-435 W3).
            return declared.to_vec();
        }
        self.ros_package
            .iter()
            .filter_map(|rp| ctx.ros_os_package(manager, rp))
            .collect()
    }
}

/// What a `[prereq.*]` package name may be resolved against — issue 1128.
///
/// A struct rather than a `std::env` read inside [`PrereqDep::packages_for`]:
/// the expansion is then a pure function of its inputs, and its tests need no
/// `set_var` — a process-global that leaks between parallel tests (issue 1101).
/// The environment is read ONCE, at the CLI edge, by [`Self::from_env`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrereqContext {
    /// The ROS distribution whose packages are being named.
    pub ros_distro: String,
    /// The host's OS release (`jammy`, `noble`) — picks a per-release
    /// override in a [`ManagerPackages`] table (phase-447 D2). `None` reads
    /// every entry's default, which is exactly the pre-D2 behaviour.
    pub os_release: Option<String>,
}

impl PrereqContext {
    /// The default distro when `$ROS_DISTRO` is unset.
    ///
    /// humble, because that is what the index documented and what every lane
    /// that did not set the variable was already installing — so this changes
    /// nothing on a host that never chose.
    pub const DEFAULT_ROS_DISTRO: &'static str = "humble";

    /// Read `$ROS_DISTRO`, falling back to [`Self::DEFAULT_ROS_DISTRO`].
    #[must_use]
    pub fn from_env() -> Self {
        let ros_distro = std::env::var("ROS_DISTRO")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| Self::DEFAULT_ROS_DISTRO.to_string());
        Self {
            ros_distro,
            os_release: host_os_release(),
        }
    }

    /// The OS package name for a ROS package under `manager` — phase-435 W3.
    ///
    /// bloom's convention: a ROS package `rmw_zenoh_cpp` is packaged as
    /// `ros-<distro>-rmw-zenoh-cpp`, underscores becoming dashes. Verified
    /// against every ROS name this tree composes by hand — nine, no exceptions.
    ///
    /// `None` where ROS is not packaged that way, which is a real answer the
    /// index already prints as "unmapped" rather than a gap to paper over. The
    /// AUR's `ros2-<distro>-*` convention is deliberately NOT here: RFC-0062
    /// amendment 4 records it as unverified, and a pattern nobody checked is
    /// how a user gets told to install a package that does not exist.
    #[must_use]
    pub fn ros_os_package(&self, manager: &str, ros_package: &str) -> Option<String> {
        let stem = ros_package.replace('_', "-");
        match manager {
            "apt" => Some(format!("ros-{}-{stem}", self.ros_distro)),
            _ => None,
        }
    }
}

impl From<&SystemDep> for PrereqDep {
    /// `[system.*]` lowered to `provider = "system"` — the alias that makes W1
    /// additive. Every field maps; none is dropped.
    fn from(d: &SystemDep) -> Self {
        Self {
            why: d.why.clone(),
            // A lowered `[system.*]` entry carries no role: the alias exists to
            // make the merge additive, and inventing a classification here
            // would put it somewhere no author chose. `check-prereq-roles`
            // reports it as unclassified, which is the truth.
            role: PrereqRole::Unclassified,
            providers: Vec::new(),
            provider: Provider::System,
            apt: d.apt.clone().into(),
            dnf: d.dnf.clone().into(),
            pacman: d.pacman.clone().into(),
            brew: d.brew.clone().into(),
            // Empty, and that is not a dropped field: `[system.*]` has no
            // `provides` to map. The legacy shape predates it, and phase-398
            // W4 retired `[system.*]` outright — an entry arriving here is a
            // pre-migration index, which by definition declares no soname
            // beyond its probe.
            provides: Vec::new(),
            source: None,
            check: d.check.clone(),
            // A lowered `[system.*]` entry names no ROS package: the alias
            // predates the field and nothing in that table is one.
            ros_package: Vec::new(),
        }
    }
}

impl SystemDep {
    /// The native package list for `manager` ("apt" | "dnf" | "pacman" |
    /// "brew"), empty when unmapped.
    pub fn packages_for(&self, manager: &str) -> &[String] {
        match manager {
            "apt" => &self.apt,
            "dnf" => &self.dnf,
            "pacman" => &self.pacman,
            "brew" => &self.brew,
            _ => &[],
        }
    }
}

/// A presence probe for a [`SystemDep`] / [`PythonDep`]. At LEAST one field —
/// validated, since serde alone would accept an empty table.
///
/// Issue 0487 — the fields are OR-ed, not exclusive: a package can need two
/// spellings to be found on two distros (libgcrypt ships a `.pc` on Arch and a
/// `libgcrypt-config` script on Ubuntu 22.04, never both), so declaring several
/// is correct usage rather than ambiguity. `336eb1724` relaxed the check and
/// left this sentence saying the opposite.
/// A version requirement on a probed command (phase-404 W1).
///
/// BOTH `min` and `exact` exist, and the pair is the point. A floor is right
/// where newer is fine — `openocd` 0.13 would serve a 0.12 pin. It is WRONG
/// where the pin is an interop contract: our cyclonedds must be the cyclonedds
/// ROS ships (issue 0507), and exceeding that breaks interop exactly as surely
/// as falling short. A single `min` would have quietly licensed the upgrade
/// that issue 0609 measured going wrong for the zenoh router.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionConstraint {
    /// Args that make the command print its version. `--version` by default,
    /// which is right for every tool in the index today.
    #[serde(default)]
    pub run: Option<String>,
    /// Lowest acceptable version (inclusive).
    #[serde(default)]
    pub min: Option<String>,
    /// The ONLY acceptable version, compared on the components `exact` names —
    /// `exact = "0.10"` accepts 0.10.5. Use where the pin is a contract.
    #[serde(default)]
    pub exact: Option<String>,
    /// Escape hatch: a literal that must appear immediately BEFORE the version
    /// in the output, when the default "first version-shaped token" is wrong.
    ///
    /// Deliberately not a regex. phase-404 W1 chose a known-shape default over
    /// per-entry patterns because a regex per entry is a second place for the
    /// index to drift; this covers the exception without opening that door.
    #[serde(default)]
    pub after: Option<String>,
}

/// The first version-shaped token in `text`, or the first after `marker`.
///
/// "Version-shaped" is a digit run containing at least one dot, which is what
/// every tool in this index prints: `Open On-Chip Debugger 0.12.0-g9ea7f3d`,
/// `QEMU emulator version 11.0.0`, `arm-none-eabi-gcc (Arm GNU Toolchain
/// 13.2.rel1 ...)`. Trailing non-numeric junk (`-g9ea7f3d`, `.rel1`) is left
/// behind by construction, since the scan stops at the first byte that is
/// neither digit nor dot.
#[must_use]
pub fn extract_version(text: &str, marker: Option<&str>) -> Option<String> {
    let hay = match marker {
        Some(m) => {
            let at = text.find(m)?;
            &text[at + m.len()..]
        }
        None => text,
    };
    let bytes = hay.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // A version token must not start mid-number (`arm-13.7` -> `13.7`, but
        // only once the `-` has ended the previous run).
        let start = i;
        let mut j = i;
        while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
            j += 1;
        }
        let tok = &hay[start..j];
        // Trailing dot is punctuation, not part of the version.
        let tok = tok.trim_end_matches('.');
        if tok.contains('.') {
            return Some(tok.to_string());
        }
        i = j.max(i + 1);
    }
    None
}

/// Compare dotted numeric versions component-wise. Missing components are 0,
/// so `0.12` and `0.12.0` compare equal.
#[must_use]
pub(crate) fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<u64> {
        v.split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (x, y) = (parts(a), parts(b));
    for i in 0..x.len().max(y.len()) {
        let ord = x
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&y.get(i).copied().unwrap_or(0));
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    std::cmp::Ordering::Equal
}

/// Does `found` satisfy the constraint? `exact` compares only the components it
/// names, so `exact = "0.10"` accepts `0.10.5` and rejects `0.11.0`.
#[must_use]
pub fn version_satisfies(found: &str, c: &VersionConstraint) -> bool {
    if let Some(want) = &c.exact {
        let depth = want.split('.').count();
        let trimmed: String = found.split('.').take(depth).collect::<Vec<_>>().join(".");
        if version_cmp(&trimmed, want) != std::cmp::Ordering::Equal {
            return false;
        }
    }
    if let Some(floor) = &c.min
        && version_cmp(found, floor) == std::cmp::Ordering::Less
    {
        return false;
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckProbe {
    /// `command -v <cmd>` succeeds.
    #[serde(default)]
    pub cmd: Option<String>,
    /// phase-404 W1 — is the found copy NEW ENOUGH? Only meaningful beside
    /// `cmd`, which is what it runs.
    ///
    /// Every other field here answers "is it present". That is the wrong
    /// question the moment a prerequisite can come from more than one provider:
    /// Ubuntu 22.04 has `openocd`, at 0.11.0 against a 0.12.0 pin, so presence
    /// and satisfaction differ by a version nobody could express.
    #[serde(default)]
    pub version: Option<VersionConstraint>,
    /// A shared library the dynamic linker can find (`ldconfig -p` on Linux;
    /// skipped elsewhere — the entry reports `unknown` there).
    ///
    /// Matches by PREFIX, so this answers "is some build of this library
    /// loadable", NOT "is the `-dev` package installed". Those differ: the
    /// runtime package ships `libfoo.so.N`, which a `sharedlib = "libfoo.so"`
    /// probe matches, while the headers and the unversioned symlink come from
    /// `-dev`. Use this when the CONSUMER needs the library at run time — a
    /// `dlopen` (bindgen/libclang) or a runtime dependency (libslirp). When the
    /// consumer compiles against headers, use [`Self::header`]; issue 0603 was
    /// this probe reporting mbedTLS present on a host with only `libmbedtls14`.
    #[serde(default)]
    pub sharedlib: Option<String>,
    /// `pkg-config --exists <name>` succeeds (dev headers).
    ///
    /// The right probe for a `-dev` package that ships a `.pc` — but many do
    /// not (Ubuntu's `libmbedtls-dev` is why `generate_mbedtls_pc_files` has to
    /// fabricate one), so [`Self::header`] covers the rest.
    #[serde(default)]
    pub pkg_config: Option<String>,
    /// A C header exists on the compiler's default search path — the honest
    /// test for a `-dev` package whose consumer `#include`s it (issue 0603).
    ///
    /// Written as the include spelling, not a path: `mbedtls/entropy.h`, so
    /// the probe and the `#include` that needs it are the same string. Checked
    /// against `/usr/include`, `/usr/local/include` and the Debian multiarch
    /// dir; Linux-only, `unknown` elsewhere, same as `sharedlib`.
    ///
    /// Not right for every `-dev` package: a VERSIONED one (`libclang-14-dev`)
    /// installs under `/usr/lib/llvm-14/include`, so a probe here would be a
    /// false negative on a host that genuinely has it.
    #[serde(default)]
    pub header: Option<String>,
    /// phase-398 W2 — the resolved binary EXECUTES.
    ///
    /// Not `cmd`, which is `command_exists`: a PATH lookup, and a store dist is
    /// not on PATH. This is the probe the motivating failure needed — the QEMU
    /// dist's path existed and the dynamic loader was the first thing to
    /// disagree (`libslirp.so.0` missing).
    ///
    /// The value is a command line; a zero exit is PRESENT. `Unknown` where it
    /// cannot answer — a foreign-platform tool cannot be run here, and "cannot
    /// execute" is not "absent".
    #[serde(default)]
    pub runs: Option<String>,
    /// phase-398 W2 — a file that must exist inside the provider's checkout.
    ///
    /// For `source`/`submodule` providers, which have no PATH entry and no
    /// soname: today their presence test is "the directory exists", which is
    /// true of an uninitialised submodule. Relative to the provider's own
    /// `dest`, so the probe does not restate a location the provider already
    /// declares.
    #[serde(default)]
    pub path: Option<String>,
    /// RFC-0097 D12 — `python3 -c "import <module>"` succeeds.
    ///
    /// Not expressible as [`Self::runs`]: that value is split on whitespace and
    /// spawned directly, so `python3 -c 'import rosidl_adapter'` becomes four
    /// argv entries and `-c` receives `'import`. And not expressible as
    /// [`Self::path`] either — the rung that motivated it is ROS's own
    /// `rosidl_adapter`, where the directory existing is a PROXY and being
    /// importable is the property. `scripts/cyclonedds/msg_to_cyclone_idl.py`
    /// says exactly that, and refuses rather than hand back a findable copy
    /// that cannot import.
    ///
    /// Asked of `python3` on PATH, which is the interpreter the build's own
    /// python steps run under. A host with no `python3` cannot answer at all,
    /// so the probe abstains rather than reporting the module absent.
    #[serde(default)]
    pub python_import: Option<String>,
    /// RFC-0097 D12 — an environment variable naming an existing DIRECTORY.
    ///
    /// The escape hatch several of our own build steps already honour
    /// (`NROS_ROSIDL_ADAPTER_BIN_DIR`). Without it a `--check` reports MISSING
    /// — and exits NONZERO — on a host that is deliberately and correctly
    /// configured. `[gated.*]` already models presence this way; this is the
    /// same question asked from a probe.
    #[serde(default)]
    pub env: Option<String>,
}

impl CheckProbe {
    fn field_count(&self) -> usize {
        [
            self.cmd.is_some(),
            self.sharedlib.is_some(),
            self.pkg_config.is_some(),
            self.header.is_some(),
        ]
        .iter()
        .filter(|b| **b)
        .count()
    }
}

/// phase-327 W1 — the Rust layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustSection {
    /// Pinned toolchains, keyed by a stable alias (`nightly-pinned`).
    #[serde(default)]
    pub toolchain: BTreeMap<String, RustToolchain>,
    /// rustup targets, keyed by a short alias.
    #[serde(default)]
    pub target: BTreeMap<String, RustTarget>,
    /// `cargo install`ed tools, keyed by binary-ish alias.
    #[serde(default, rename = "cargo-tool")]
    pub cargo_tool: BTreeMap<String, RustCargoTool>,
    /// Issue 1304 — how a host with NO Rust toolchain gets one.
    #[serde(default)]
    pub rustup: Option<RustupInstaller>,
    /// RFC-0104 D2 (phase-485 W1) — the registry PIN SET: a tracked,
    /// registry-only `Cargo.lock` holding one version per semver-compatible
    /// range, relative to the index's directory. A leaf lock is seeded from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_pins: Option<String>,
    /// The closed-graph roots that keep their own tracked `Cargo.lock`, each a
    /// subset of [`registry_pins`](Self::registry_pins), relative to the index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_roots: Vec<String>,
}

/// Issue 1304 — the pinned `rustup-init` `nros setup <board>` runs on a host
/// that has no Rust toolchain at all.
///
/// Every board needs one: the runtime a project links (`nros-c`/`nros-cpp`) is
/// compiled from the SDK root by Corrosion at configure time. A checkout gets
/// rustup from `scripts/bootstrap.sh`; an installed toolchain had nothing, and
/// its configure stopped in Corrosion's `FindRust` with `rustc` not found while
/// `nros setup` had printed only a remedy.
///
/// A dist row like any other: a pinned URL + sha256, verified before it runs,
/// so what executes is what the index names — not whatever `sh.rustup.rs`
/// serves that day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustupInstaller {
    /// rustup's own release — the `archive/<version>/` the dist URLs pin.
    pub version: String,
    /// Alias of the `[rust.toolchain.*]` installed as the host's DEFAULT
    /// toolchain, which is the one Corrosion builds with.
    pub toolchain: String,
    /// `rustup-init`, per host key.
    #[serde(default)]
    pub dist: BTreeMap<String, DistArtifact>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustToolchain {
    /// rustup channel (`nightly-2026-04-11`, `stable`).
    pub channel: String,
    #[serde(default)]
    pub components: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustTarget {
    pub triple: String,
    /// Alias of the `[rust.toolchain.*]` this target installs under; `None`
    /// = the default toolchain.
    #[serde(default)]
    pub toolchain: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustCargoTool {
    /// The crates.io crate name (`cargo-nextest`).
    #[serde(rename = "crate")]
    pub crate_name: String,
    #[serde(default)]
    pub version: Option<String>,
    /// `cargo install --locked` (default true).
    #[serde(default = "default_true")]
    pub locked: bool,
    #[serde(default)]
    pub check: Option<CheckProbe>,
}

/// phase-327 W1 — one Python dependency, provisioned by apt where apt can
/// answer and by pip where it cannot (issue 1481).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PythonDep {
    /// The PyPI distribution name.
    pub pip: String,
    /// The IMPORT name, when it differs from [`Self::pip`] (`PyYAML` ->
    /// `yaml`, `empy` -> `em`). See [`Self::module`].
    #[serde(rename = "module", default)]
    pub module_name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    /// The apt package(s) that provide this, in the `[prereq.*]` shape — a flat
    /// list, or a per-release table (issue 1481; RFC-0099 D9 / phase-447 D2).
    ///
    /// Declaring it does NOT make the remedy apt: the resolver asks the host's
    /// apt for a candidate first, so a release — or a host without the ROS 2
    /// apt repo, which is `python3-catkin-pkg`'s and
    /// `python3-colcon-common-extensions`'s only source — falls back to pip by
    /// MEASUREMENT.
    #[serde(default)]
    pub apt: ManagerPackages,
    /// The UPSTREAM rosdep key this dependency is declared under, for an entry
    /// that is not ours — issue 1484.
    ///
    /// Set by [`SdkIndex::python_layer`] on a `[source.*.python.<key>]`
    /// dependency (issue 1483): `empy` and `lark` are `rosidl_adapter`'s and
    /// `rosidl_parser`'s own `<exec_depend>`s, carried because `[source.rosidl]`
    /// serves the ROS-LESS host, where the maintainer's "install the apt ROS
    /// package and let apt resolve it" has no ROS package to install.
    /// `check-python-entry-provenance` refuses it on an authored `[python.*]`
    /// entry: an upstream dependency belongs beside the tree that needs it.
    ///
    /// It is not a second spelling of [`Self::apt`]: the KEY is upstream's and
    /// the apt NAME is the pinned `nros-rosdep-snapshot.toml`'s answer to it,
    /// and `check-python-entry-provenance` requires the two to agree. The
    /// snapshot maps `python3-lark-parser` to `python3-lark` — a rename we were
    /// hand-copying one edge of.
    #[serde(default)]
    pub rosdep: Option<String>,
    /// Why this entry has no apt provider, when it has none.
    ///
    /// EXACTLY ONE of this and [`Self::apt`] is set, enforced in
    /// [`SdkIndex::validate`]: an entry that says nothing about apt reads as
    /// overlooked, and `west` / `clang-format` are decisions, not oversights.
    /// Same per-field rule as the sizing descriptor's `[<section>.refused]` —
    /// a value or a reason, never a silent default.
    #[serde(default)]
    pub apt_refused: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub check: Option<CheckProbe>,
}

impl PythonDep {
    /// The name an `import` statement uses.
    ///
    /// Authored where it differs from the PyPI name; otherwise DERIVED, because
    /// a second spelling of a fact that usually agrees is how the two drift.
    /// Used both for the shadow probe and — when the entry declares no `check`
    /// — as the probe itself.
    #[must_use]
    pub fn module(&self) -> String {
        match &self.module_name {
            Some(m) => m.clone(),
            None => self.pip.replace('-', "_"),
        }
    }

    /// The apt names that apply on `release`, as declared.
    #[must_use]
    pub fn apt_packages(&self, release: Option<&str>) -> &[String] {
        self.apt.for_release(release)
    }
}

/// A named `[reference.*]` source grouping (Phase 197.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceEntry {
    /// `[source.*]` names this reference set pulls.
    #[serde(default)]
    pub sources: Vec<String>,
}

/// An RMW's host package set — the orthogonal RMW axis (Phase 191.6.a).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RmwEntry {
    /// The index package names (`[tool]`/`[source]`/`[gated]`) this RMW's host
    /// side needs — e.g. `["zenohd"]`, `["xrce-agent"]`, `["cyclonedds"]`.
    #[serde(default)]
    pub packages: Vec<String>,
    /// `[source.*]` names built with the app for this RMW (Phase 197.2). Consumed
    /// by `tools/setup.sh` (the local dev provisioner), NOT by `nros setup` —
    /// recorded here so the index is the single source manifest.
    #[serde(default)]
    pub build_sources: Vec<String>,
    /// Opt-in dev `[source.*]` (full upstream repos, for hacking on the RMW).
    #[serde(default)]
    pub dev_sources: Vec<String>,
}

/// A prebuilt host tool: a per-host `dist` map + an optional `source` fallback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolPackage {
    pub version: String,
    /// issue 2716 -- does every contributor host need this tool, or only a host
    /// that asked for it?
    ///
    /// `nros doctor` compares the store with every pin, and needs this to know
    /// which ABSENT tool is a gap and which is a choice. It lives here, on the
    /// row, rather than as a list in the doctor: a second list of tool names is
    /// the drift this index exists to remove. A `[board.*]` row is the other
    /// half of the answer and is not repeated here: a tool a board lists is
    /// required for `nros doctor --board <that board>` whatever this says.
    ///
    /// `Option` only so a hand-written test row need not carry it; every row
    /// in `nros-sdk-index.toml` does, held by
    /// `every_indexed_tool_states_whether_it_is_required`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<ToolNeed>,
    /// The exact upstream revision the prebuilt is built/repackaged from (Phase
    /// 191.2) — e.g. ARM `13.2.rel1`, xPack `14.2.0-3`, a fork branch. The SSOT
    /// the build scripts consume (as the `build-tool.yml` `upstream` input)
    /// instead of hardcoding/hand-deriving it. For tools with a `source` recipe
    /// this equals `source.ref`; recorded here too for dist-only tools.
    #[serde(default)]
    pub upstream: Option<String>,
    /// host key (`<os>-<arch>`, e.g. `linux-x86_64`) → prebuilt artifact.
    #[serde(default)]
    pub dist: BTreeMap<String, DistArtifact>,
    /// Build-from-source recipe used when no `dist` matches the host.
    #[serde(default)]
    pub source: Option<ToolSource>,
    /// phase-327 W4 (RFC-0062) — `[system.*]` keys this tool's DIST needs at
    /// RUNTIME (e.g. qemu-nros links `libslirp.so.0` dynamically, which stock
    /// Ubuntu does not ship). `nros setup --tool` checks + names them before
    /// the smoke check can fail with a bare loader error.
    #[serde(default)]
    pub system: Vec<String>,
    /// issue 0929 — commands that must WORK once the dist is installed.
    ///
    /// `system` answers "are the libraries it links present?". That is not the
    /// same question as "does it run", and the gap is not hypothetical:
    /// `arm-none-eabi-gdb` resolves every shared library it names and still
    /// does nothing, because ARM embeds a Python that fails to initialise. So
    /// `--check` reported `[OK]` for a toolchain with a dead debugger — the
    /// exact shape issue 0926 removed for openocd, reappearing one cause over.
    #[serde(default)]
    pub smoke: Vec<SmokeCheck>,
    /// phase-431 W3 — prefix-relative paths (`bin/nros`) that must be reachable
    /// by BARE NAME from `$NROS_HOME/bin`, which is the one directory a user
    /// puts on PATH.
    ///
    /// The store accumulates versions and the link always points at the NEWEST
    /// installed one, so `nros` means one command however many versions are
    /// present. That is the promise; `sdk_store::front_newest` is where it is
    /// kept.
    ///
    /// This is NOT `scripts/sdk-path-tools.txt`. That list puts a store `bin/`
    /// dir on PATH for tools an RTOS `make` or a cmake `find_program` invokes
    /// by bare name, and `nros` must never be on it: it would shadow the
    /// checkout's own CLI in a contributor's shell, which `just doctor` now
    /// fails on (phase-431 W2) and `nros build` refuses (W1).
    #[serde(default)]
    pub front: Vec<String>,
    /// issue 1259 — the directory INSIDE the prefix that is the tool's root,
    /// when the archive is not prefix-rooted.
    ///
    /// Most dists here are repackaged into the mirror shape (`<prefix>/bin/…`),
    /// so the prefix IS the root and this is `None`. The Zephyr SDK is upstream's
    /// own tarball, which carries a top-level `zephyr-sdk-<version>/` and is
    /// unpacked without `--strip-components` — so the root is one level down, and
    /// three different things needed to know it: `post_install`'s working
    /// directory, a `smoke` probe's argv base, and `nros sdk-path`.
    ///
    /// `{version}` is substituted from [`ToolPackage::version`], so the entry
    /// states the layout once and cannot drift from the pin on the next bump.
    /// That drift is the objection the smoke-or-reason baseline recorded against
    /// probing this pair at all, and it is what this key removes.
    #[serde(default)]
    pub subdir: Option<String>,
    /// issue 1259 — the step that turns an UNPACKED prefix into a USABLE one.
    ///
    /// Download → verify → unpack answers "did the bytes arrive". For a bundle
    /// that is DESIGNED to be completed by its own installer it does not answer
    /// "is the tool there": `zephyr-sdk-1-0-1` pins upstream's `_minimal`
    /// tarball, whose toolchains are separate downloads its `setup.sh` fetches.
    /// Without this key `nros setup --tool zephyr-sdk-1-0-1` exited 0 over 68 MB
    /// with no `gnu/arm-zephyr-eabi` in it, and the first `west build` failed
    /// inside `FindZephyr-sdk.cmake` naming neither the missing toolchain nor
    /// the step that should have fetched it.
    ///
    /// Run with [`Self::root_of`] as its working directory, and RECORDED in
    /// `.nros-provenance` on success only — so a second `nros setup` is a no-op
    /// and a prefix whose post-install failed is resumed at this step rather
    /// than re-downloaded.
    #[serde(default)]
    pub post_install: Option<PostInstall>,
    /// The ONE environment variable that names an install of this tool
    /// somewhere else (RFC-0103 D3 rung 2, D6), as `[source.*]` rows have.
    ///
    /// Its value is an install ROOT: the directory holding `bin/`, the same
    /// shape as the store's `<store>/<tool>/<pin>`. `nros locate tool <name>`
    /// and every build-side resolver of the tool read it first, so the CLI and
    /// the build cannot answer differently (phase-581 W17). A row with no
    /// `env` takes no environment override.
    #[serde(default)]
    pub env: Option<String>,
    /// Variables that once overrode this tool and are now REFUSED where read,
    /// each refusal naming [`Self::env`] (phase-581 W17). Listed here so the
    /// config-reads gate knows a resolver reads them only to refuse them.
    #[serde(default)]
    pub retired_env: Vec<String>,
    /// `system` resolved to its `[prereq.*]` entries — filled by
    /// [`SdkIndex::parse`], never authored.
    ///
    /// phase-447 D1: the floor probe runs where the install is PLANNED, and the
    /// planner is handed one tool. Its soname half ("does this host lack a lib
    /// the dist links, which its package manager does not even package on this
    /// release?") needs the prereq rows, so they travel with the tool rather than
    /// widening every planner call site. A `ToolPackage` deserialized outside
    /// `parse` carries none, and that half then abstains — never refuses.
    #[serde(skip)]
    pub system_deps: Vec<(String, PrereqDep)>,
}

/// `[retired.<name>]` -- a host tool nano-ros no longer ships (issue 2716).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetiredTool {
    /// The commit that deleted the `[tool.<name>]` row.
    pub since: String,
    /// What replaced it, in one line.
    pub reason: String,
}

/// `[tool.*] need` -- issue 2716.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolNeed {
    /// Every contributor host needs it: the gate runs it whatever the scope
    /// (`cargo-nextest`, `clang-format`, `corrosion`, `make`, `ninja`). Absent
    /// is a gap, and `nros doctor` warns with the setup command.
    Required,
    /// Provisioned on request: a platform scope's infra, a debugging aid, a
    /// cache. Absent is a choice, and `nros doctor` says nothing about it.
    OptIn,
}

/// `[build_type.<name>]` — the host tools a builder needs present.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildTypeEntry {
    /// `[prereq.*]` keys, which `SdkIndex::validate` checks exist.
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub why: Option<String>,
}

/// `[tool.<name>.post_install]` — the step that COMPLETES an install (issue 1259).
///
/// Deliberately the same free-form shell as a dist's `install` and a source
/// recipe's `install`: the thing being run is somebody else's installer, and a
/// schema for its arguments would be a second model of a program we do not own.
/// What this type adds over a bare string is the two facts the install path
/// needs: it runs in the tool's ROOT (`prefix` + `subdir`), and its text is what
/// gets recorded as "done", so changing the command re-runs it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostInstall {
    /// Shell command, run with the tool ROOT as its working directory.
    /// `{root}` and `{prefix}` are substituted, as `install` substitutes
    /// `{archive}`/`{prefix}`.
    pub run: String,
    /// What it completes, in prose — printed while it runs, because these are
    /// the long steps (the Zephyr SDK's own installer fetches toolchains) and a
    /// silent multi-minute pause reads as a hang.
    ///
    /// Required: a post-install that cannot say what it is for is a shell
    /// command in a data file, and the next reader has no way to judge it.
    pub why: String,
}

/// One "does it actually run?" probe for a `[tool.*]` dist (issue 0929).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmokeCheck {
    /// Argv, relative to the install prefix (`bin/arm-none-eabi-gdb --version`).
    pub run: String,
    /// Substring the command must print. Checked on stdout AND stderr, because
    /// a tool is free to write its banner to either.
    ///
    /// Required, and the reason is the bug that motivated this: gdb EXITS 0
    /// while printing nothing at all, so an exit-status probe calls it healthy.
    /// Asserting on output is what distinguishes "ran" from "started".
    pub expect: String,
    /// issue 1744 — the host keys (`linux-x86_64`, …) this probe applies to;
    /// empty means every host the tool has a dist for.
    ///
    /// A probe names a PATH, and for an upstream bundle that path can be
    /// host-shaped: the Zephyr SDK's `dtc` lives under
    /// `sysroots/x86_64-pokysdk-linux/` on x86_64, and macOS gets no host tools
    /// at all. Without this a probe written for one host would fail the
    /// install on every other.
    #[serde(default)]
    pub hosts: Vec<String>,
}

impl SmokeCheck {
    /// Does this probe apply on `host` (a [`host_key`])?
    pub fn applies_to(&self, host: &str) -> bool {
        self.hosts.is_empty() || self.hosts.iter().any(|h| h == host)
    }
}

/// A board's required SDK package set — the board→toolchain SSOT (Phase 191.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardEntry {
    /// Target arch family (descriptive: `cortex-m3`, `riscv32`, `x86_64`, …).
    #[serde(default)]
    pub arch: Option<String>,
    /// Platform / RTOS (descriptive: `bare-metal`, `freertos`, `posix`, …).
    #[serde(default)]
    pub platform: Option<String>,
    /// The index package names (`[tool]`/`[source]`/`[gated]`) this board needs.
    /// Explicit — no derivation, no board-name guessing. May be empty (e.g. an
    /// ESP32-C3 board whose riscv32 toolchain is rustup-managed).
    #[serde(default)]
    pub packages: Vec<String>,
    /// `[source.*]` names built with the app for this board (Phase 197.2).
    /// Consumed by `tools/setup.sh`, NOT by `nros setup <board>` (they're
    /// target-compiled with the app, not host tools) — recorded here so the
    /// index is the single source manifest.
    #[serde(default)]
    pub build_sources: Vec<String>,
    /// Opt-in dev `[source.*]` (full upstream repos, for in-tree development).
    #[serde(default)]
    pub dev_sources: Vec<String>,
}

/// A prebuilt artifact for one host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistArtifact {
    pub url: String,
    pub sha256: String,
    /// How to turn the downloaded file into a populated prefix, when the
    /// default cannot.
    ///
    /// Default (absent): `tar -xf <archive> -C <prefix>` — right for the
    /// `.tar.zst` assets on the nano-ros-sdk mirror, which are built to unpack
    /// prefix-rooted (`bin/…`).
    ///
    /// It is wrong for an UPSTREAM asset, and that is the case this exists for.
    /// Policy is prebuilt-when-upstream-ships-one, source only as fallback, so
    /// the index has to take assets shaped the way their projects publish them
    /// rather than the way our mirror does. ninja's `ninja-linux.zip` is both
    /// kinds of wrong at once: not a tar, and a bare binary with no `bin/`.
    ///
    /// Free-form shell, like `[tool.*.source].install` — the same reason, that
    /// the unpack step genuinely varies per project and a fixed vocabulary of
    /// archive types would just be a smaller ad-hoc recipe. `{archive}` is the
    /// downloaded file, `{prefix}` the install prefix.
    #[serde(default)]
    pub install: Option<String>,
    /// phase-447 D1 (RFC-0099 D5) — the oldest HOST this artifact runs on,
    /// MEASURED from its own binaries by `scripts/sdk/measure-dist-floor.py`.
    ///
    /// `nros setup` compares the host against it BEFORE downloading, and a host
    /// below it falls back to the source recipe with the reason printed —
    /// instead of paying for the download, unpacking, and dying at the loader.
    /// `check-dist-floors` requires every dist row to carry one (a ratchet).
    #[serde(default)]
    pub floor: Option<DistFloor>,
}

/// What a host must provide for one prebuilt artifact to RUN — phase-447 D1.
///
/// Compatibility is a RANGE, not an identity (RFC-0099 D5 rejected a
/// `linux-x86_64-glibc2.35` host key for exactly that reason): a glibc 2.39
/// host runs a 2.35 binary. So a floor is a set of MINIMUMS against the half of
/// the runtime that `nano-ros-sdk`'s `bundle.sh` deliberately does NOT bundle —
/// the loader/libc family and the C++ runtime — plus, for macOS, the deployment
/// target.
///
/// The OTHER half — a named dep a newer host no longer ships (`libpython3.10`
/// on noble) — is not a number and is not here: it is the tool's `system = [..]`
/// list read against the prereq's per-release package names (phase-447 D2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistFloor {
    /// Highest `GLIBC_x.y` symbol version any ELF in the dist references.
    #[serde(default)]
    pub glibc: Option<String>,
    /// Highest `GLIBCXX_3.4.N` referenced against a libstdc++ the dist does
    /// NOT bundle — i.e. the host's. Written as `3.4.N`.
    #[serde(default)]
    pub glibcxx: Option<String>,
    /// Highest macOS deployment target (`LC_BUILD_VERSION.minos`).
    #[serde(default)]
    pub macos: Option<String>,
    /// MEASURED to have no floor — e.g. a static musl binary (no `PT_INTERP`,
    /// no `DT_NEEDED`). The value is the reason, so "none" is never a blank.
    #[serde(default)]
    pub none: Option<String>,
}

impl DistFloor {
    /// Shape rules, per host column. A floor field that cannot apply to the
    /// host it sits on (`macos` on a Linux artifact) is refused rather than
    /// ignored: an ignored floor is a floor nobody is checking.
    pub fn validate(&self, tool: &str, host: &str) -> Result<()> {
        let is_mac = host.starts_with("macos-");
        let numeric = |v: &str| !v.is_empty() && v.split('.').all(|p| p.parse::<u64>().is_ok());
        let fields = [
            ("glibc", &self.glibc),
            ("glibcxx", &self.glibcxx),
            ("macos", &self.macos),
        ];
        let set: Vec<&str> = fields
            .iter()
            .filter(|(_, v)| v.is_some())
            .map(|(n, _)| *n)
            .collect();
        if let Some(reason) = &self.none {
            if reason.trim().is_empty() {
                bail!("[tool.{tool}] dist.{host}: `floor.none` must say WHY there is no floor");
            }
            if !set.is_empty() {
                bail!(
                    "[tool.{tool}] dist.{host}: `floor.none` excludes {}",
                    set.join("/")
                );
            }
            return Ok(());
        }
        if set.is_empty() {
            bail!(
                "[tool.{tool}] dist.{host}: an empty `floor = {{}}` says nothing — measure it \
                 (scripts/sdk/measure-dist-floor.py) or write `none = \"<why>\"`"
            );
        }
        for (name, v) in fields {
            let Some(v) = v else { continue };
            if !numeric(v) {
                bail!("[tool.{tool}] dist.{host}: `floor.{name} = {v:?}` is not a dotted version");
            }
            let applies = if name == "macos" { is_mac } else { !is_mac };
            if !applies {
                bail!(
                    "[tool.{tool}] dist.{host}: `floor.{name}` cannot apply to a {host} \
                     artifact — a floor nobody can check is not a floor"
                );
            }
        }
        Ok(())
    }
}

/// The source-build fallback recipe — installs into the same prefix as `dist`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSource {
    /// Git remote to fetch from. Mutually exclusive with [`url`](Self::url);
    /// exactly one of the two must be set (checked by `validate`).
    #[serde(default)]
    pub git: Option<String>,
    /// Git ref (tag/sha) — pinned in lockstep with the prebuilt `version`.
    #[serde(rename = "ref", default)]
    pub git_ref: Option<String>,
    /// A source TARBALL to fetch instead of cloning.
    ///
    /// Exists because git is not always a way to get a buildable tree. GNU
    /// make's git tree at `4.4.1` ships no `configure` at all — only
    /// `bootstrap`, which wants autoconf/automake/gettext and pulls gnulib —
    /// so the release tarball is the only sane input, and a git-only schema
    /// pushed `make` out of the index into an ad-hoc `just` recipe.
    ///
    /// The archive is fetched, sha256-verified and unpacked into the build
    /// directory with `--strip-components=1`, so `configure`/`install` see the
    /// project root exactly as the git path leaves it. Everything after the
    /// fetch is therefore identical between the two modes.
    #[serde(default)]
    pub url: Option<String>,
    /// Checksum for [`url`](Self::url). Required with it — an unverified
    /// download is a supply-chain hole, and the git path gets its integrity
    /// from the pinned ref.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Configure step; `{prefix}` is substituted with the install prefix.
    #[serde(default)]
    pub configure: Option<String>,
    /// Build + install step.
    #[serde(default)]
    pub install: Option<String>,
    /// Issue 0374 direction 4 — honour the CHECKOUT's own `rust-toolchain.toml`
    /// instead of building with the workspace's pinned channel.
    ///
    /// Default `false`: a recipe whose checkout pins a different Rust version
    /// makes rustup download a whole second toolchain during `nros setup`,
    /// unannounced (zenoh 1.7.2 pins 1.85.0 and does exactly that). Building it
    /// with the channel the workspace already has avoids the download.
    ///
    /// Set `true` for a recipe that genuinely needs its own pin — a
    /// nightly-only crate cannot be built by a stable channel, and forcing one
    /// would turn a working recipe into a compile error.
    #[serde(default)]
    pub respect_toolchain: bool,
    /// A second build from the same tree, on the hosts it names, into the same
    /// prefix: `[tool.<t>.source.extra]`.
    #[serde(default)]
    pub extra: Option<ToolSourceExtra>,
}

// Issue 2852's follow-up -- QEMU's user mode (`qemu-aarch64`, which runs the
// linux-aarch64-musl board's images on an x86_64 host) must be a STATIC
// build, so it cannot share the system emulators' configure (dynamic, with
// the bundled glib and slirp). The prebuilt's build script
// (nano-ros-sdk's build-qemu.sh) reads this same table, so the two roads
// build the same binary.
/// A second build from a tool's source tree, into the same prefix, after the
/// first: its own `configure` and `install`, run only on `hosts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSourceExtra {
    /// The host keys it runs on (`linux-x86_64`); elsewhere it is skipped.
    pub hosts: Vec<String>,
    /// Configure step, from the source tree's root; `{prefix}` is the
    /// install prefix.
    pub configure: String,
    /// Build + install step, from the source tree's root.
    pub install: String,
}

/// A package compiled with the user's app for their chosen target.
///
/// Phase 195.B — `[source.*]` provisioning is data-driven: `nros setup`
/// fetches the source into [`dest`](Self::dest) from index data, never a
/// hardcoded `third-party/` path. `submodule` is an optional *mode hint*:
/// - **clone mode** (`git` + `ref` + `dest`, no `submodule`): fresh
///   `git clone`@`ref`. Here the two fields ARE the pin — nothing else records
///   it — so they are required in practice even though the type allows `None`.
/// - **submodule mode** (`submodule` + `dest`, and NO `git`/`ref`):
///   `git submodule update --init <submodule>`, then the gitlink sha.
///
/// Issue 0602 — submodule mode carried `git`/`ref` too, described here as
/// recording "the canonical pin (the SSOT — so `.gitmodules` and the index
/// can't drift)". That claim was false in both halves. The provisioning path
/// never reads them: it takes `submodule`, runs `submodule update --init`, and
/// resolves the commit with `ls-tree HEAD <path>`. And `.gitmodules` plus the
/// gitlink already hold that fact AUTHORITATIVELY, with git enforcing them —
/// so the index held a third recording that nothing kept true, and it had
/// drifted on 6 of the 14 entries (threadx named upstream at a commit one
/// behind our fork's).
///
/// They are gone from those entries. Provenance for a submodule is
/// `.gitmodules` + the gitlink, which is the copy that cannot silently disagree
/// with what gets checked out.
///
/// A source with no fetch fields at all has no provisioning step (e.g. a
/// host-built package whose tree already lives in the workspace).
/// Where a `[source.*]` is provisioned. Defaults to `Workspace` so every
/// existing entry keeps its meaning with no edit — the migration is opt-in, one
/// source at a time, which is what makes it reviewable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceLocation {
    #[default]
    Workspace,
    Store,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePackage {
    pub version: String,
    /// The ONE environment variable that overrides where this tree is
    /// (RFC-0103 D3 rung 2, D6). Declared here so every resolver reads the same
    /// name — `nros_build_paths::locate` applies it, re-rooted per issue 1280.
    /// A row with no `env` takes no environment override.
    #[serde(default)]
    pub env: Option<String>,
    /// Git URL to clone (clone mode). Mutually exclusive with `submodule`.
    #[serde(default)]
    pub git: Option<String>,
    /// Git ref (tag/branch/sha) to check out — pinned in lockstep with
    /// `version`. Required in clone mode.
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    /// Workspace-relative destination the source is provisioned into. The
    /// index is the SSOT — never a path baked into the `nros` binary.
    ///
    /// Ignored when [`Self::location`] is `Store`: a store entry's path is
    /// DERIVED from name + version, never authored, so two versions cannot
    /// collide and nobody can spell it two ways (RFC-0095 D2).
    #[serde(default)]
    pub dest: Option<String>,
    /// WHERE this source is provisioned — phase-440, RFC-0095 D1/D2.
    ///
    /// `workspace` (the default) keeps the historical behaviour: a
    /// workspace-relative `dest`, which for `third-party/*` sits beside PINNED
    /// SUBMODULE SOURCE and is what phase-440 W3's ratchet exists to stop
    /// growing. `store` puts it in `$NROS_HOME/sources/<name>/<version>`,
    /// outside every checkout (D1, so no second checkout can own it) and keyed
    /// by version (D2, so two versions coexist and two checkouts share one).
    #[serde(default)]
    pub location: SourceLocation,
    /// `.gitmodules` path when the canonical source is a committed submodule;
    /// `nros setup` runs `git submodule update --init <path>` instead of a
    /// fresh clone. `git`/`ref` still record the pin (SSOT) in this mode.
    #[serde(default)]
    pub submodule: Option<String>,
    /// Shallow-fetch the submodule (`--depth 1`). Default `true` — pins lag the
    /// upstream branch tip, and `git submodule update --depth 1` fetches the
    /// pinned SHA directly (fetch-by-SHA), so this is a true depth-1 checkout,
    /// not a deepen-to-reach-pin. Set `shallow = false` for a source whose
    /// upstream rejects reachable-SHA shallow fetches. Submodule mode only.
    #[serde(default = "default_true")]
    pub shallow: bool,
    /// Recurse into the source's own nested submodules (`--recursive`). Default
    /// `true`. Only affects a source that *has* nested submodules; it never
    /// pulls sibling top-level sources (e.g. PX4-Autopilot is a separate
    /// `[source.*]`, not nested in `px4-rs`). Set `recursive = false` to pin a
    /// source to its top tree only. Submodule mode only.
    #[serde(default = "default_true")]
    pub recursive: bool,
    /// RFC-0097 D12 — a TARGET BUILD pulls this in, so no board provisions it
    /// and `nros setup <board>` cannot pre-empt it.
    ///
    /// `rosidl` is the motivating one: it rides `[rmw.cyclonedds]`, which a
    /// plain `nros setup <board>` (rmw defaults to zenoh) never resolves, so a
    /// host with no ROS met it as a BUILD FAILURE deep inside the cyclone
    /// msg→IDL step. The failure text there is already right; the TIMING was
    /// wrong. Setting this puts the source on `nros setup --check`, which is
    /// where "what will a build need" is the question being asked.
    ///
    /// This is NOT the top-level `build_sources` set, which is what the ROOT
    /// workspace needs on every host — and whose own comment explicitly
    /// excludes the cross-only trees, `rosidl` among them.
    #[serde(default)]
    pub build_stage: bool,
    /// Issue 1834 — the tree's own build WRITES into it (NuttX is configured
    /// and built in place: `.config`, `include/nuttx/config.h`, the
    /// `nros-nuttx-export-<arch>/` snapshots). `nros_build_paths::locate`
    /// then does not put the whole tree on a build script's rerun watch —
    /// cargo takes the newest mtime under a watched directory, so one arch's
    /// kernel build would re-run every other arch's scripts and read their
    /// fixtures as stale. Callers watch the files they actually read.
    #[serde(default)]
    pub builds_in_place: bool,
    /// Does the build have this ALREADY, from somewhere that is not our
    /// vendored copy?
    ///
    /// The tree at `dest` is the LAST rung of a ladder, not the only one — a
    /// host with ROS sourced has `rosidl_adapter` and needs nothing
    /// provisioned. Without this probe a `--check` would report every such host
    /// MISSING and exit nonzero. `None` ⇒ the presence test is just "is `dest`
    /// populated".
    #[serde(default)]
    pub check: Option<CheckProbe>,
    /// Issue 1483 — the python modules THIS source's own code needs, keyed by
    /// the UPSTREAM rosdep key its `package.xml` declares them under.
    ///
    /// `rosidl`'s `rosidl_adapter` needs `em` and `rosidl_parser` needs `lark`.
    /// Those are upstream's `<exec_depend>`s, not ours, so they are not
    /// `[python.*]` entries (the maintainer's rule: the index does not carry
    /// transitive dependencies). On a host with the ROS apt repo, apt resolves
    /// them through `ros-<edition>-rosidl-adapter`. The ROS-less host has no
    /// such package, so the source names them itself. Each entry is a TRACKED
    /// mirror of one edge of upstream's manifest at `ref`, and
    /// `check-python-entry-provenance` compares it with that manifest. The apt
    /// NAME is never authored: it is the pinned `nros-rosdep-snapshot.toml`'s
    /// answer to the key ([`SdkIndex::python_layer`]).
    #[serde(default)]
    pub python: BTreeMap<String, SourcePythonDep>,
    /// Issue 2068 — `[prereq.*]` keys the BUILD that reads this tree needs on
    /// the host, the same list a `[tool.*]` carries as `system = [..]` and read
    /// by the same plan code ([`crate::cmd::setup`]'s `SessionPlan`), so
    /// `nros setup <board>` names them before anything is fetched.
    ///
    /// `nuttx-kernel` is the motivating one: NuttX's own build unzips the
    /// `dtc`/`libmetal` archives it downloads, and its `tools/configure.sh`
    /// runs `kconfig-tweak` from the kconfig-frontends tools. Neither is a
    /// fetch dependency, so they live on the source rather than on any tool
    /// the board provisions.
    #[serde(default)]
    pub system: Vec<String>,
    /// Issue 2533 -- why this pin is an INTEROP decision (the tree must match
    /// what a peer ships, e.g. the Cyclone DDS ROS ships). Present, an
    /// override that replaces the pinned tree is announced by every build
    /// road (`nros_build_paths::locate::interop_override`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interop: Option<String>,
    /// Issue #6532 — archives the tree's OWN build would download, provided
    /// instead by `nros setup` into the store (pinned by sha256), so the build
    /// makes no network request. `nuttx-kernel` is the motivating one: its
    /// `make context` fetched dtc, libmetal and open-amp from GitHub, and a
    /// bad download of the last two stuck in the tree. The tree's build reads
    /// them from [`crate::orchestration::sdk_store::source_archives_dir`]
    /// (`nros locate source-archives <name>`), by each entry's `name`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<SourceArchive>,
}

/// One archive a `[source.*]` tree's build reads — issue #6532.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceArchive {
    /// The file name the tree's build asks for (`dtc.zip`).
    pub name: String,
    /// Where `nros setup` fetches it.
    pub url: String,
    /// Its sha256, verified before it is placed.
    pub sha256: String,
}

/// One python dependency a `[source.*]` tree's own code declares — issue 1483.
///
/// The key it sits under is upstream's rosdep key. Everything here is a fact
/// rosdep does not carry: the PyPI and import names, and OUR version
/// constraint, if we have one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePythonDep {
    /// The source-relative `package.xml` that declares the key as an
    /// `<exec_depend>`.
    pub from: String,
    /// The PyPI distribution name.
    pub pip: String,
    /// The import name, when it differs from [`Self::pip`].
    #[serde(default)]
    pub module: Option<String>,
    /// OUR constraint, never upstream's: a rosdep key carries no version.
    #[serde(default)]
    pub version: Option<String>,
    /// Why we constrain [`Self::version`]. Required with it.
    #[serde(default)]
    pub version_why: Option<String>,
}

fn default_true() -> bool {
    true
}

// Hand-rolled so `SourcePackage::default()` matches the serde defaults
// (`shallow`/`recursive` default to `true`); a `#[derive(Default)]` would make
// the bools `false` and silently diverge from a TOML-parsed entry.
impl Default for SourcePackage {
    fn default() -> Self {
        Self {
            version: String::new(),
            env: None,
            git: None,
            git_ref: None,
            dest: None,
            // phase-440 — matches `#[serde(default)]`, so a hand-built default
            // and a TOML-parsed entry with no `location` agree. This impl exists
            // BECAUSE `#[derive(Default)]` would diverge on the bools; a new
            // field that disagrees here is the same bug one row down.
            location: SourceLocation::Workspace,
            submodule: None,
            shallow: true,
            recursive: true,
            build_stage: false,
            builds_in_place: false,
            check: None,
            python: BTreeMap::new(),
            system: Vec::new(),
            interop: None,
            archives: Vec::new(),
        }
    }
}

/// How a [`SourcePackage`] is provisioned (Phase 195.B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceProvision {
    /// `git clone <git> @ <ref>` into `dest`.
    Clone,
    /// `git submodule update --init <submodule>` (dest is the submodule path).
    Submodule,
    /// No fetch step — the tree already lives in the workspace.
    None,
}

impl SourcePackage {
    /// Which provisioning mode this entry declares (Phase 195.B).
    pub fn provision(&self) -> SourceProvision {
        if self.submodule.is_some() {
            SourceProvision::Submodule
        } else if self.git.is_some() {
            SourceProvision::Clone
        } else {
            SourceProvision::None
        }
    }
}

/// A license-gated package: never fetched or built; `nros setup` instructs the
/// user and `nros doctor` checks the `env` var points at the installed SDK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatedPackage {
    pub version: String,
    pub env: String,
    #[serde(default)]
    pub installer: Option<String>,
}

impl SdkIndex {
    /// The whole python layer: OUR `[python.*]` entries, plus each
    /// `[source.*.python.<key>]` dependency, whose apt names are the rosdep
    /// snapshot's answer to its key — issue 1483.
    ///
    /// A source dependency the snapshot does not map (or no snapshot at all)
    /// keeps an EMPTY apt list with the reason in `apt_refused`, so the remedy
    /// falls to pip and says why, rather than inventing a package name.
    #[must_use]
    pub fn python_layer(
        &self,
        snapshot: Option<&crate::orchestration::rosdep_snapshot::RosdepSnapshot>,
    ) -> Vec<(String, PythonDep)> {
        let mut out: Vec<(String, PythonDep)> = self
            .python
            .iter()
            .map(|(a, p)| (a.clone(), p.clone()))
            .collect();
        for (name, src) in &self.source {
            for (key, dep) in &src.python {
                let apt = snapshot
                    .and_then(|s| s.key.get(key))
                    .map(|e| e.apt.clone())
                    .unwrap_or_default();
                let apt_refused = apt.is_empty().then(|| {
                    format!(
                        "rosdep key `{key}` maps to no apt package in nros-rosdep-snapshot.toml"
                    )
                });
                out.push((
                    dep.pip.clone(),
                    PythonDep {
                        pip: dep.pip.clone(),
                        module_name: dep.module.clone(),
                        version: dep.version.clone(),
                        apt: ManagerPackages::Every(apt),
                        rosdep: Some(key.clone()),
                        apt_refused,
                        // The apt NAME is the snapshot's, so the entry says the
                        // name is unprobed rather than reading as verified here.
                        why: Some(format!(
                            "UPSTREAM {name}'s: {} <exec_depend>{key}</exec_depend> at {}; \
                             apt name {}",
                            dep.from,
                            src.version,
                            crate::orchestration::rosdep_snapshot::RosdepSnapshot::PROVENANCE_NOTE
                        )),
                        check: None,
                    },
                ));
            }
        }
        out
    }

    /// Where a prereq's `path` probe resolves against, if its provider has a
    /// checkout at all.
    ///
    /// phase-398 W2. Only `submodule`/`source` providers have one: an OS
    /// package has no directory we own, and a `sdk` dist lives in the store
    /// under a version we do not know here. Returning `None` makes the probe
    /// abstain (`Unknown`) rather than test against a guessed root.
    ///
    /// The location comes from the provider's own `dest`, so the prereq entry
    /// never restates a path the `[source.*]` entry already declares — one
    /// fact, one place.
    #[must_use]
    pub fn prereq_checkout_dir(
        &self,
        key: &str,
        dep: &PrereqDep,
        repo_root: &Path,
    ) -> Option<std::path::PathBuf> {
        let wants_checkout = dep
            .provider_chain()
            .iter()
            .any(|p| matches!(p, Provider::Submodule | Provider::Source));
        if !wants_checkout {
            return None;
        }
        let class_key = dep.source.as_deref().unwrap_or(key);
        let dest = self.source.get(class_key)?.dest.as_ref()?;
        Some(repo_root.join(dest))
    }

    /// One warning per `[system.<key>]` still declared — W4's retirement notice.
    ///
    /// RETURNED, not printed, and the suppression flag is a PARAMETER. That is
    /// deliberate and it is the lesson from phase-383 W1.f, which shipped a
    /// correct, well-tested deprecation lint with NO production caller: its
    /// warning reached nobody, and a removal on that basis would have landed on
    /// users who were never told. A warning observable only on stderr under an
    /// ambient env var cannot be tested for REACHABILITY, which is the property
    /// that was missing.
    #[must_use]
    pub fn deprecated_system_table_warnings(&self, suppressed: bool) -> Vec<String> {
        if suppressed || self.system.is_empty() {
            return Vec::new();
        }
        let mut keys: Vec<&String> = self.system.keys().collect();
        keys.sort();
        // RFC-0062, amended 2026-08-29.
        vec![format!(
            "[system.*] is deprecated and becomes [prereq.*]: {} entr(ies) still \
             declared — {}. Each is already read \
             as `provider = \"system\"`, so renaming the table header is the \
             whole migration. Removal at the next minor version. Set \
             NROS_SUPPRESS_DEPRECATION=1 to silence.",
            keys.len(),
            keys.iter()
                .take(4)
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(", ")
                + if keys.len() > 4 { ", …" } else { "" },
        )]
    }

    /// A key declared in BOTH tables — illegal once the merge is complete.
    ///
    /// `genromfs` was in `[tool.*]` and `[system.*]` at once, tied together only
    /// by prose in `why` ("the [tool.genromfs] source recipe is the store
    /// alternative"). `[prereq.*]` expresses that as one entry with an ordered
    /// `providers` list, so the duplication has a replacement and can be
    /// refused rather than tolerated.
    #[must_use]
    pub fn duplicate_prereq_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .prereq
            .keys()
            .filter(|k| self.system.contains_key(*k))
            .cloned()
            .collect();
        out.sort();
        out
    }

    /// Every prerequisite, `[prereq.*]` and `[system.*]` together.
    ///
    /// THE accessor: no consumer reads either table directly, because one that
    /// reads only `[system.*]` sees a shrinking half of the SSoT while the
    /// migration runs, and one that reads only `[prereq.*]` sees an empty table
    /// today. Both spellings coexist by design until W4 retires the alias.
    ///
    /// `[prereq.*]` WINS on a duplicate key. A key in both is a migration in
    /// progress — the new entry is the intended one — and W4 adds the gate that
    /// makes the overlap illegal once it should no longer exist.
    #[must_use]
    pub fn prereqs(&self) -> BTreeMap<String, PrereqDep> {
        let mut out: BTreeMap<String, PrereqDep> = self
            .system
            .iter()
            .map(|(k, v)| (k.clone(), PrereqDep::from(v)))
            .collect();
        for (k, v) in &self.prereq {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    /// Read, parse, + validate an `nros-sdk-index.toml`.
    pub fn load(path: &Path) -> Result<Self> {
        // Issue 2485 — the index decides toolchain pins and preflight skips,
        // so on the configure path it is a stamp input.
        let raw = crate::configure_stamp::read_external(path)
            .wrap_err_with(|| format!("failed to read SDK index {}", path.display()))?;
        let idx =
            Self::parse(&raw).wrap_err_with(|| format!("invalid SDK index {}", path.display()))?;
        idx.validate()
            .wrap_err_with(|| format!("invalid SDK index {}", path.display()))?;
        Ok(idx)
    }

    /// Parse from a string (schema only — no cross-reference validation, so unit
    /// tests can parse partial fixtures). [`load`] additionally [`validate`]s.
    pub fn parse(raw: &str) -> Result<Self> {
        let mut idx: Self = toml::from_str(raw).wrap_err("invalid nros-sdk-index.toml schema")?;
        // phase-447 D1 — resolve each tool's `system` keys once, so the floor
        // probe can read them with only the tool in hand. An unknown key is
        // skipped here and refused by `validate`, which names it.
        let prereqs = idx.prereqs();
        for tool in idx.tool.values_mut() {
            tool.system_deps = tool
                .system
                .iter()
                .filter_map(|k| prereqs.get(k).map(|d| (k.clone(), d.clone())))
                .collect();
        }
        Ok(idx)
    }

    /// Phase 191.4 — every `[board.*].packages` name must be a defined
    /// `[tool]`/`[source]`/`[gated]` package. Phase 191.6.a extends this to
    /// `[rmw.*].packages`. Catches typos/renames that would otherwise silently
    /// skip (a board's/RMW's tool would just not install).
    pub fn validate(&self) -> Result<()> {
        // issue 2716 -- a retired name that is also a live row would make the
        // doctor call an installed, pinned tool retired.
        if let Some(name) = self.retired.keys().find(|n| self.tool.contains_key(*n)) {
            bail!("'{name}' is both a [tool.{name}] row and [retired.{name}]");
        }
        // phase-581 W17 -- a retired override needs a live one to name.
        for (name, t) in &self.tool {
            if !t.retired_env.is_empty() && t.env.is_none() {
                bail!(
                    "[tool.{name}] retires {:?} but has no `env` for the refusal to name",
                    t.retired_env
                );
            }
            if let Some(e) = t.env.as_ref().filter(|e| t.retired_env.contains(e)) {
                bail!("[tool.{name}] lists `{e}` as both its env and retired");
            }
        }
        let known = |pkg: &str| {
            self.tool.contains_key(pkg)
                || self.source.contains_key(pkg)
                || self.gated.contains_key(pkg)
        };
        for (board, entry) in &self.board {
            for pkg in &entry.packages {
                if !known(pkg) {
                    bail!(
                        "board '{board}' references undefined package '{pkg}' \
                         (not a [tool]/[source]/[gated] entry)"
                    );
                }
            }
        }
        for (rmw, entry) in &self.rmw {
            for pkg in &entry.packages {
                if !known(pkg) {
                    bail!(
                        "rmw '{rmw}' references undefined package '{pkg}' \
                         (not a [tool]/[source]/[gated] entry)"
                    );
                }
            }
        }
        // phase-447 F1 — a Zephyr module may only name a manifest line that
        // exists, and a module we DO fetch must carry its size. The second
        // half is what makes `--dry-run` able to price the set at all: an
        // entry with no `approx_mb` prints as an unknown cost, which is the
        // state issue 1275 was about, one level up.
        //
        // A WITHHELD module (`lines = []`) is exempt from the size rule on
        // purpose — it costs nothing, so demanding a figure for it would push
        // authors to invent one.
        for (name, m) in &self.zephyr_module {
            for line in &m.lines {
                if !ZEPHYR_MANIFEST_LINES.iter().any(|(l, _)| l == line) {
                    let known: Vec<&str> = ZEPHYR_MANIFEST_LINES.iter().map(|(l, _)| *l).collect();
                    bail!(
                        "zephyr_module '{name}' names Zephyr line '{line}', \
                         which is not one this repo carries ({})",
                        known.join(", ")
                    );
                }
            }
            if m.is_fetched() && m.approx_mb.is_none() {
                bail!(
                    "zephyr_module '{name}' is fetched (lines = {:?}) but has \
                     no `approx_mb`, so `nros setup zephyr --dry-run` cannot \
                     price it. Measure it \
                     (`du -sm` on a populated workspace) and record it.",
                    m.lines
                );
            }
        }
        // phase-435 W2 — a build type may only name keys that exist. The whole
        // point of the axis is that these are REAL prereqs, not the invented
        // rows amendment 3 rejected.
        let prereq_keys = self.prereqs();
        for (bt, entry) in &self.build_type {
            for pkg in &entry.packages {
                if !prereq_keys.contains_key(pkg) {
                    bail!(
                        "build_type '{bt}' names '{pkg}', which is not a \
                         [prereq.*] key"
                    );
                }
            }
        }
        // phase-327 W1 — the new classes' cross-references and probe shapes.
        // Against the MERGED table: a `[tool.*] system = [..]` reference is
        // satisfied by either spelling while both exist, or the W4 rename of
        // `[system.*]` → `[prereq.*]` would break every such reference at once.
        let prereq_keys = self.prereqs();
        // phase-447 D2 — a per-release table names releases, and a key that is
        // not a plausible release name (a typo'd manager nested one level too
        // deep, an uppercase codename) would silently never match a host.
        for (key, dep) in &prereq_keys {
            for mgr in ["apt", "dnf", "pacman", "brew"] {
                let Some(pk) = dep.manager_packages(mgr) else {
                    continue;
                };
                for rel in pk.releases() {
                    let ok = rel
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c));
                    if rel.is_empty() || !ok {
                        bail!(
                            "[prereq.{key}] {mgr}.{rel:?} is not a release name — use the \
                             host's VERSION_CODENAME (`noble`) or VERSION_ID (`40`), or \
                             `default` for every other release"
                        );
                    }
                }
            }
        }
        for (name, src) in &self.source {
            for key in &src.system {
                if !prereq_keys.contains_key(key) {
                    bail!(
                        "source '{name}' declares build system dep '{key}' \
                         with no [prereq.{key}] entry"
                    );
                }
            }
        }
        for (name, tool) in &self.tool {
            // phase-447 D1 — a floor's SHAPE; its presence is the ratchet's job
            // (`check-dist-floors`), so an index mid-migration still loads.
            for (host, d) in &tool.dist {
                if let Some(f) = &d.floor {
                    f.validate(name, host)?;
                }
            }
            for key in &tool.system {
                if !prereq_keys.contains_key(key) {
                    bail!(
                        "tool '{name}' declares runtime system dep '{key}' \
                         with no [prereq.{key}] entry"
                    );
                }
            }
            // A source recipe fetches from EXACTLY ONE place. Both fields are
            // `Option` so either mode parses, which means neither and both are
            // now expressible states — and both fail late and confusingly
            // (neither: an empty build dir and a configure that "cannot find
            // ./configure"; both: whichever the executor happens to check
            // first, silently). Reject them here, where the message can say
            // which tool.
            if let Some(src) = &tool.source {
                match (&src.git, &src.url) {
                    (Some(_), Some(_)) => bail!(
                        "[tool.{name}.source] sets both `git` and `url` — a \
                         recipe fetches from exactly one place"
                    ),
                    (None, None) => bail!(
                        "[tool.{name}.source] sets neither `git` nor `url` — \
                         nothing to fetch"
                    ),
                    _ => {}
                }
                if src.git.is_some() && src.git_ref.is_none() {
                    bail!("[tool.{name}.source] has `git` but no `ref` to pin it to");
                }
                // Unverified download = supply-chain hole. The git path gets
                // its integrity from the pinned ref; the url path has only this.
                if src.url.is_some() && src.sha256.is_none() {
                    bail!("[tool.{name}.source] has `url` but no `sha256` to verify it");
                }
            }
        }
        for (key, dep) in &self.system {
            if dep.apt.is_empty()
                && dep.dnf.is_empty()
                && dep.pacman.is_empty()
                && dep.brew.is_empty()
            {
                bail!("[system.{key}] maps to no package manager at all");
            }
            // issue 0487 — AT LEAST one, not exactly one. The single-probe rule
            // assumed every dependency has one right existence test, and
            // libgcrypt refuted it: Arch's libgcrypt 1.12 ships `libgcrypt.pc`
            // and NO `libgcrypt-config`, Ubuntu 22.04's 1.9 ships the script and
            // no `.pc`. Either probe alone is a false negative on one of the two
            // hosts, and a false negative here HARD-BLOCKS `nros setup` while
            // telling the user to sudo-install a package they already have.
            // Probes are OR-ed (see `run_probe`), so declaring both answers
            // "is the dev package installed" on both distros.
            if let Some(check) = &dep.check
                && check.field_count() == 0
            {
                bail!(
                    "[system.{key}].check must set at least one of cmd/sharedlib/pkg_config/header"
                );
            }
        }
        for (alias, target) in &self.rust.target {
            if let Some(tc) = &target.toolchain
                && !self.rust.toolchain.contains_key(tc)
            {
                bail!(
                    "[rust.target.{alias}] references undefined toolchain alias '{tc}' \
                     (not a [rust.toolchain.*] entry)"
                );
            }
        }
        if let Some(r) = &self.rust.rustup {
            if !self.rust.toolchain.contains_key(&r.toolchain) {
                bail!(
                    "[rust.rustup] installs toolchain alias '{}', which is not a \
                     [rust.toolchain.*] entry",
                    r.toolchain
                );
            }
            if r.dist.is_empty() {
                bail!(
                    "[rust.rustup] declares no dist — a host with no Rust toolchain has nothing to run"
                );
            }
        }
        for (alias, tool) in &self.rust.cargo_tool {
            if let Some(check) = &tool.check
                && check.field_count() != 1
            {
                bail!("[rust.cargo-tool.{alias}].check must set exactly one probe field");
            }
        }
        for (alias, py) in &self.python {
            if let Some(check) = &py.check
                && check.field_count() != 1
            {
                bail!("[python.{alias}].check must set exactly one probe field");
            }
            // Issue 1481 — every entry STATES its apt position. Silence is what
            // made eight pip-only entries look deliberate when six of them had
            // an apt package all along, so an entry that neither declares nor
            // refuses apt is refused here rather than read as a decision.
            // Issue 1484 — a `rosdep` key is a claim about where the apt NAMES
            // come from, so an entry that refuses apt cannot carry one, and an
            // entry that carries one must declare the names it resolved to.
            // (That the names AGREE with the snapshot is the gate's job — it
            // needs a second file, which this parse deliberately does not.)
            if let Some(key) = &py.rosdep {
                if py.apt.is_empty() {
                    bail!(
                        "[python.{alias}] declares `rosdep = \"{key}\"` and no `apt` — the key \
                         names where the apt PACKAGE NAMES come from, so an entry with none \
                         says nothing resolvable; drop the key or declare what it resolves to"
                    );
                }
                if let Some(reason) = py.apt_refused.as_deref() {
                    bail!(
                        "[python.{alias}] declares BOTH `rosdep = \"{key}\"` and \
                         `apt_refused = \"{reason}\"` — a rosdep key IS an apt position; keep one"
                    );
                }
            }
            match (py.apt.is_empty(), py.apt_refused.as_deref()) {
                (true, None) => bail!(
                    "[python.{alias}] states no apt position — set `apt = [\"python3-...\"]` \
                     if apt packages it (the remedy then prefers apt, which is what keeps a \
                     `pip3 install --user` copy from shadowing the build ROS was compiled \
                     against), or `apt_refused = \"<why>\"` if it does not"
                ),
                (false, Some(reason)) => bail!(
                    "[python.{alias}] declares BOTH `apt` and `apt_refused = \"{reason}\"` — \
                     a refusal beside a declaration says nothing true; keep one"
                ),
                _ => {}
            }
        }
        // Issue 1483 — a source's python deps are upstream's edges, keyed by
        // upstream's rosdep key. A key that is not a python key, a constraint
        // with no reason, or a module also declared as one of OURS would each
        // make the layer say two things about one import.
        for (name, src) in &self.source {
            for (key, dep) in &src.python {
                if !key.starts_with("python3-") {
                    bail!(
                        "[source.{name}.python.{key}] is not a rosdep python key — the table \
                         is keyed by the `<exec_depend>` upstream's `{}` declares",
                        dep.from
                    );
                }
                if dep.version.is_some() != dep.version_why.is_some() {
                    bail!(
                        "[source.{name}.python.{key}] needs `version` and `version_why` \
                         together — the constraint is OURS, so it says why"
                    );
                }
                let module = dep
                    .module
                    .clone()
                    .unwrap_or_else(|| dep.pip.replace('-', "_"));
                if let Some((alias, _)) = self.python.iter().find(|(_, p)| p.module() == module) {
                    bail!(
                        "[source.{name}.python.{key}] and [python.{alias}] both declare `import \
                         {module}` — keep the one whose dependency it is"
                    );
                }
            }
        }
        // Phase 195.B — a `[source.*]` provisioning recipe must be coherent so
        // `nros setup` can act on it without guessing. `submodule` mode needs a
        // `dest` and its pin (`git`/`ref`); clone mode (a `git` with no
        // `submodule`) needs both `ref` and `dest`.
        for (name, src) in &self.source {
            match src.provision() {
                SourceProvision::Clone => {
                    if src.git_ref.is_none() {
                        bail!("source '{name}' has `git` but no `ref` (clone needs a pinned ref)");
                    }
                    // phase-440 — a STORE source derives its path from name +
                    // version, so `dest` is not merely optional there: it is
                    // meaningless, and an authored one would be a second
                    // spelling of a location the store already knows. Both
                    // directions are refused so the two cannot disagree.
                    match src.location {
                        SourceLocation::Workspace if src.dest.is_none() => bail!(
                            "source '{name}' has `git` but no `dest` (where to provision it). \
                             A store source needs no `dest` — set location = \"store\"."
                        ),
                        SourceLocation::Store if src.dest.is_some() => bail!(
                            "source '{name}' has location = \"store\" AND a `dest`. The store \
                             path is DERIVED from name + version; drop the `dest`."
                        ),
                        _ => {}
                    }
                }
                SourceProvision::Submodule => {
                    if src.dest.is_none() {
                        bail!("source '{name}' has `submodule` but no `dest`");
                    }
                    // RFC-0103 D5 (phase-484 W3) — the row states its pin, so
                    // it can be read where there is no gitlink: an installed
                    // SDK root, and the store's `<version>+<sha8>` key.
                    // `check-source-refs` holds both equal to git.
                    if src.git.is_none() || src.git_ref.is_none() {
                        bail!(
                            "source '{name}' has `submodule` but no `git`/`ref` — the pin \
                             must be readable without a checkout (in a checkout, \
                             `check-source-refs.py --write` states it)"
                        );
                    }
                }
                SourceProvision::None => {}
            }
        }
        // RFC-0097 D12 — a build-stage source is REPORTED by `nros setup
        // --check`, and the report asks whether its provisioned directory is
        // populated. What it needs is therefore a RESOLVABLE LOCATION, which is
        // not the same as an authored `dest`: phase-440 (RFC-0095 D1/D2) gives a
        // store source a DERIVED path and removes its `dest` precisely so nobody
        // can spell that location twice.
        //
        // Requiring `dest` here was the first version of this rule, and it was
        // wrong in the one case that exists: `rosidl` is both the only
        // build-stage source and a store source, so the two rules landing
        // together would have refused the shipped index and left every `nros`
        // unable to read its own manifest. `source_dir_of` answers both shapes,
        // so the check is "can anything name where this lives".
        for (name, src) in &self.source {
            let resolvable = src.dest.is_some() || src.location == SourceLocation::Store;
            if src.build_stage && !resolvable {
                bail!(
                    "source '{name}' is `build_stage = true` but nothing says where it \
                     lives — `nros setup --check` reports it by asking whether its \
                     provisioned directory is populated. Give it a `dest`, or \
                     location = \"store\" for a version-keyed path the store derives"
                );
            }
        }
        Ok(())
    }
}

impl ToolPackage {
    /// The prebuilt artifact for `host` (e.g. `linux-x86_64`), if one exists.
    pub fn dist_for(&self, host: &str) -> Option<&DistArtifact> {
        self.dist.get(host)
    }

    /// Whether this tool can be installed on `host` — a matching prebuilt, or a
    /// source recipe to fall back to. (`false` ⇒ no prebuilt + no source.)
    pub fn installable_on(&self, host: &str) -> bool {
        self.dist.contains_key(host) || self.source.is_some()
    }

    /// The tool's ROOT inside `prefix` — issue 1259, and the ONE spelling of it.
    ///
    /// Four things resolve a path against an install: the post-install step's
    /// working directory, a `smoke` probe's argv, `nros sdk-path`, and whatever
    /// a consumer exports. Before this they each knew (or, in
    /// `scripts/lib/zephyr-sdk.sh`, hand-appended) the tarball's own top-level
    /// directory. That is a fact about the ARTIFACT, so it belongs in the index
    /// row that names the artifact, and everyone else asks.
    ///
    /// `{version}` is substituted so `subdir = "zephyr-sdk-{version}"` tracks the
    /// pin. Nothing else is: a `subdir` is a directory name, not a recipe.
    pub fn root_of(&self, prefix: &Path) -> PathBuf {
        tool_root(prefix, self.subdir.as_deref(), &self.version)
    }
}

/// [`ToolPackage::root_of`] against an explicit version — the free-function core.
///
/// `front_newest` resolves the NEWEST installed version rather than the pinned
/// one (a deliberate difference: the fronted command must not silently
/// downgrade), so it cannot go through the `ToolPackage`. Two callers, ONE
/// substitution — a second `replace("{version}", …)` a few modules over is how
/// a pattern language grows a dialect.
pub fn tool_root(prefix: &Path, subdir: Option<&str>, version: &str) -> PathBuf {
    match subdir {
        None => prefix.to_path_buf(),
        Some(sub) => prefix.join(sub.replace("{version}", version)),
    }
}

/// The current host key (`<os>-<arch>`), matching `dist` map keys.
pub fn host_key() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other, // x86_64, riscv64, …
    };
    format!("{}-{arch}", std::env::consts::OS) // linux / macos / windows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// issue 1744 — a host-scoped probe applies only where it says.
    #[test]
    fn smoke_hosts_scope_a_probe() {
        let any = SmokeCheck {
            run: "bin/x --version".into(),
            expect: "x".into(),
            hosts: vec![],
        };
        assert!(any.applies_to("linux-x86_64") && any.applies_to("macos-arm64"));
        let one = SmokeCheck {
            hosts: vec!["linux-x86_64".into()],
            ..any.clone()
        };
        assert!(one.applies_to("linux-x86_64"));
        assert!(
            !one.applies_to("macos-arm64"),
            "a scoped probe must not run elsewhere"
        );
    }

    const SAMPLE: &str = r#"
[tool.qemu]
version = "11.0-nros1"
dist.linux-x86_64 = { url = "https://github.com/org/nano-ros-sdk/releases/download/qemu-11.0-nros1/qemu-linux-x86_64.tar.zst", sha256 = "aa" }
dist.macos-arm64  = { url = "https://example/qemu-macos-arm64.tar.zst", sha256 = "bb" }
[tool.qemu.source]
git = "https://github.com/org/qemu"
ref = "v11.0-nros1"
configure = "./configure --prefix={prefix} --target-list=arm-softmmu"
install = "make -j && make install"

[tool.arm-none-eabi-gcc]
version = "13.2"
dist.linux-x86_64 = { url = "https://example/arm-gcc-linux-x86_64.tar.zst", sha256 = "cc" }

[source.freertos-kernel]
version = "10.6.2"

[gated.nv-spe-fsp]
version = "36.3"
env = "NV_SPE_FSP_DIR"
installer = "nvidia-sdk-manager"
"#;

    #[test]
    fn parses_tool_source_and_gated_sections() {
        let idx = SdkIndex::parse(SAMPLE).expect("sample parses");
        assert_eq!(idx.tool.len(), 2);
        assert_eq!(idx.source.len(), 1);
        assert_eq!(idx.gated.len(), 1);

        let qemu = &idx.tool["qemu"];
        assert_eq!(qemu.version, "11.0-nros1");
        assert_eq!(qemu.dist_for("linux-x86_64").unwrap().sha256, "aa");
        assert!(qemu.dist_for("windows-x86_64").is_none());
        let src = qemu.source.as_ref().expect("qemu has a source recipe");
        assert_eq!(src.git_ref.as_deref(), Some("v11.0-nros1")); // the `ref` key
        assert!(src.configure.as_deref().unwrap().contains("{prefix}"));

        assert_eq!(idx.source["freertos-kernel"].version, "10.6.2");
        assert_eq!(idx.gated["nv-spe-fsp"].env, "NV_SPE_FSP_DIR");
    }

    /// A source recipe fetches from exactly one place. Both `git` and `url` are
    /// `Option`, so "neither" and "both" became expressible the moment the
    /// tarball mode landed — and both fail LATE and confusingly if they get
    /// past here (neither: an empty build dir and a configure that cannot find
    /// `./configure`; both: whichever the executor checks first, silently).
    #[test]
    fn tool_source_fetches_from_exactly_one_place() {
        let both = SdkIndex::parse(
            "[tool.t]\nversion=\"1\"\n[tool.t.source]\ngit=\"g\"\nref=\"r\"\n\
             url=\"u\"\nsha256=\"s\"\n",
        )
        .expect("parses");
        let err = both
            .validate()
            .expect_err("both git and url must be rejected");
        assert!(format!("{err}").contains("exactly one place"), "{err}");

        let neither =
            SdkIndex::parse("[tool.t]\nversion=\"1\"\n[tool.t.source]\nconfigure=\"x\"\n")
                .expect("parses");
        let err = neither.validate().expect_err("neither must be rejected");
        assert!(format!("{err}").contains("nothing to fetch"), "{err}");

        // An unverified download is a supply-chain hole; the git path gets its
        // integrity from the pinned ref, the url path has only the checksum.
        let no_sum = SdkIndex::parse("[tool.t]\nversion=\"1\"\n[tool.t.source]\nurl=\"u\"\n")
            .expect("parses");
        let err = no_sum
            .validate()
            .expect_err("url without sha256 must be rejected");
        assert!(format!("{err}").contains("sha256"), "{err}");

        let no_ref = SdkIndex::parse("[tool.t]\nversion=\"1\"\n[tool.t.source]\ngit=\"g\"\n")
            .expect("parses");
        let err = no_ref
            .validate()
            .expect_err("git without ref must be rejected");
        assert!(format!("{err}").contains("no `ref`"), "{err}");

        // And the two legal shapes still pass.
        for ok in [
            "[tool.t]\nversion=\"1\"\n[tool.t.source]\ngit=\"g\"\nref=\"r\"\n",
            "[tool.t]\nversion=\"1\"\n[tool.t.source]\nurl=\"u\"\nsha256=\"s\"\n",
        ] {
            SdkIndex::parse(ok)
                .expect("parses")
                .validate()
                .expect("legal shape");
        }
    }

    #[test]
    fn installable_on_uses_dist_or_source_fallback() {
        let idx = SdkIndex::parse(SAMPLE).unwrap();
        // qemu: prebuilt for linux, source fallback covers any host.
        assert!(idx.tool["qemu"].installable_on("linux-x86_64"));
        assert!(idx.tool["qemu"].installable_on("freebsd-riscv64")); // via source
        // arm-gcc: prebuilt only for linux-x86_64, no source → not installable elsewhere.
        assert!(idx.tool["arm-none-eabi-gcc"].installable_on("linux-x86_64"));
        assert!(!idx.tool["arm-none-eabi-gcc"].installable_on("macos-arm64"));
    }

    #[test]
    fn unknown_field_is_rejected() {
        let bad = "[tool.qemu]\nversion = \"1\"\nbogus = true\n";
        assert!(SdkIndex::parse(bad).is_err());
    }

    #[test]
    fn validate_rejects_board_referencing_undefined_package() {
        // qemu defined; board references it (ok) + a typo'd one (rejected).
        let ok = SdkIndex::parse("[tool.qemu]\nversion=\"1\"\n[board.x]\npackages=[\"qemu\"]\n")
            .unwrap();
        assert!(ok.validate().is_ok());

        let bad = SdkIndex::parse("[tool.qemu]\nversion=\"1\"\n[board.x]\npackages=[\"qemoo\"]\n")
            .unwrap();
        let err = bad.validate().unwrap_err().to_string();
        assert!(err.contains("undefined package 'qemoo'"), "{err}");

        // source + gated names are valid package targets too.
        let src_gated = SdkIndex::parse(
            "[source.lwip]\nversion=\"1\"\n[gated.fvp]\nversion=\"1\"\nenv=\"E\"\n\
             [board.b]\npackages=[\"lwip\",\"fvp\"]\n",
        )
        .unwrap();
        assert!(src_gated.validate().is_ok());
    }

    #[test]
    fn source_provision_modes_parse_and_validate() {
        // Clone mode: git + ref + dest.
        let clone = SdkIndex::parse(
            "[source.lwip]\nversion=\"2.2.0\"\ngit=\"https://example/lwip.git\"\n\
             ref=\"STABLE-2_2_0\"\ndest=\"third-party/freertos/lwip\"\n",
        )
        .unwrap();
        let lwip = &clone.source["lwip"];
        assert_eq!(lwip.provision(), SourceProvision::Clone);
        assert_eq!(lwip.git_ref.as_deref(), Some("STABLE-2_2_0")); // the `ref` key
        assert!(clone.validate().is_ok());

        // Submodule mode: submodule + dest + the pin it states.
        let sm = SdkIndex::parse(
            "[source.threadx]\nversion=\"6.4.1\"\nsubmodule=\"third-party/threadx/kernel\"\n\
             dest=\"third-party/threadx/kernel\"\ngit=\"https://e/t.git\"\nref=\"abc\"\n",
        )
        .unwrap();
        assert_eq!(sm.source["threadx"].provision(), SourceProvision::Submodule);
        assert!(sm.validate().is_ok());

        // ...and without the pin it is refused: an installed root could not
        // provision it (RFC-0103 D5).
        let unpinned = SdkIndex::parse(
            "[source.threadx]\nversion=\"6.4.1\"\nsubmodule=\"third-party/threadx/kernel\"\n\
             dest=\"third-party/threadx/kernel\"\n",
        )
        .unwrap();
        assert!(
            unpinned
                .validate()
                .unwrap_err()
                .to_string()
                .contains("no `git`/`ref`")
        );

        // No-fetch mode: version only.
        let none = SdkIndex::parse("[source.x]\nversion=\"1\"\n").unwrap();
        assert_eq!(none.source["x"].provision(), SourceProvision::None);
        assert!(none.validate().is_ok());
    }

    #[test]
    fn source_submodule_with_pin_is_valid_and_submodule_mode() {
        // git/ref accompany submodule (record the pin/SSOT) — valid, and the
        // mode is Submodule (submodule update preferred over clone).
        let sm = SdkIndex::parse(
            "[source.x]\nversion=\"1\"\ngit=\"https://e/x.git\"\nref=\"abc123\"\n\
             dest=\"third-party/x\"\nsubmodule=\"third-party/x\"\n",
        )
        .unwrap();
        assert!(sm.validate().is_ok());
        assert_eq!(sm.source["x"].provision(), SourceProvision::Submodule);
    }

    #[test]
    fn source_provision_incoherence_is_rejected() {
        // git without ref.
        let no_ref = SdkIndex::parse("[source.x]\nversion=\"1\"\ngit=\"u\"\ndest=\"d\"\n").unwrap();
        assert!(
            no_ref
                .validate()
                .unwrap_err()
                .to_string()
                .contains("no `ref`")
        );

        // git without dest.
        let no_dest = SdkIndex::parse("[source.x]\nversion=\"1\"\ngit=\"u\"\nref=\"r\"\n").unwrap();
        assert!(
            no_dest
                .validate()
                .unwrap_err()
                .to_string()
                .contains("no `dest`")
        );
    }

    /// phase-327 W1 (RFC-0062) — the new classes round-trip, cross-refs are
    /// validated, and probe shapes must be unambiguous.
    #[test]
    fn system_rust_python_classes_parse_and_validate() {
        let idx = SdkIndex::parse(
            r#"
[system.libslirp]
why = "runtime dep of the qemu dist"
apt = ["libslirp0"]
dnf = ["libslirp"]
check = { sharedlib = "libslirp.so.0" }

[system.gnu-parallel]
apt = ["parallel"]
brew = ["parallel"]
check = { cmd = "parallel" }

[tool.qemu]
version = "11.0-nros2"
system = ["libslirp"]

[rust.toolchain.nightly-pinned]
channel = "nightly-2026-04-11"
components = ["rustfmt", "clippy"]

[rust.target.riscv32imc]
triple = "riscv32imc-unknown-none-elf"
toolchain = "nightly-pinned"

[rust.cargo-tool.nextest]
crate = "cargo-nextest"
check = { cmd = "cargo-nextest" }

[python.west]
pip = "west"
apt_refused = "PyPI only"
check = { cmd = "west" }
"#,
        )
        .expect("new classes parse");
        assert!(idx.validate().is_ok());
        assert_eq!(idx.system["libslirp"].packages_for("apt"), ["libslirp0"]);
        assert_eq!(idx.system["libslirp"].packages_for("dnf"), ["libslirp"]);
        assert!(idx.system["libslirp"].packages_for("pacman").is_empty());
        assert_eq!(idx.tool["qemu"].system, ["libslirp"]);
        assert_eq!(idx.rust.cargo_tool["nextest"].crate_name, "cargo-nextest");
        assert!(
            idx.rust.cargo_tool["nextest"].locked,
            "locked defaults true"
        );
        assert_eq!(idx.python["west"].pip, "west");

        // A tool naming an undefined system key is a validation error.
        let dangling = SdkIndex::parse("[tool.qemu]\nversion=\"1\"\nsystem=[\"nope\"]\n").unwrap();
        let err = dangling.validate().unwrap_err().to_string();
        // phase-398 W4 — the message names `[prereq.*]`, the table a reader
        // should add the entry to now. The validator checks the MERGED set, so
        // a `[system.*]` entry still satisfies the reference while the alias
        // lives; only the wording moved.
        assert!(err.contains("no [prereq.nope] entry"), "{err}");

        // Issue 1481 — an entry that says NOTHING about apt is refused, because
        // silence is exactly what made six apt-provided packages look
        // deliberately pip-only for as long as they did. The two mutations
        // below are this gate's negative controls: each parses fine and is
        // caught only by `validate`.
        // Issue 1484 — a `rosdep` key is an apt POSITION, so it has to
        // resolve to names and cannot sit beside a refusal.
        assert!(
            SdkIndex::parse("[python.lark]\npip = \"lark\"\nrosdep = \"python3-lark-parser\"\n")
                .unwrap()
                .validate()
                .is_err(),
            "a rosdep key with no apt names resolves to nothing"
        );
        assert!(
            SdkIndex::parse(
                "[python.lark]\npip = \"lark\"\nrosdep = \"python3-lark-parser\"\n\
                 apt_refused = \"no\"\n"
            )
            .unwrap()
            .validate()
            .is_err(),
            "a rosdep key beside apt_refused states two apt positions"
        );
        let upstream = SdkIndex::parse(
            "[python.lark]\npip = \"lark\"\nrosdep = \"python3-lark-parser\"\n\
             apt = [\"python3-lark\"]\n",
        )
        .unwrap();
        upstream.validate().unwrap();
        assert_eq!(
            upstream.python["lark"].rosdep.as_deref(),
            Some("python3-lark-parser"),
            "the KEY is upstream's spelling; the apt NAME is the snapshot's answer to it"
        );
        let silent = SdkIndex::parse("[python.lark]\npip = \"lark\"\n").unwrap();
        let err = silent.validate().unwrap_err().to_string();
        assert!(err.contains("states no apt position"), "{err}");

        let both = SdkIndex::parse(
            "[python.lark]\npip = \"lark\"\napt = [\"python3-lark\"]\napt_refused = \"no\"\n",
        )
        .unwrap();
        let err = both.validate().unwrap_err().to_string();
        assert!(err.contains("declares BOTH"), "{err}");

        // And the module name is DERIVED where it agrees with the PyPI name,
        // authored only where it does not — one spelling, two facts.
        let named = SdkIndex::parse(
            "[python.pyyaml]\npip = \"PyYAML\"\nmodule = \"yaml\"\napt = [\"python3-yaml\"]\n",
        )
        .unwrap();
        assert!(named.validate().is_ok());
        assert_eq!(named.python["pyyaml"].module(), "yaml");
        assert_eq!(
            named.python["pyyaml"].apt_packages(Some("jammy")),
            ["python3-yaml"]
        );
        let derived =
            SdkIndex::parse("[python.colcon]\npip = \"colcon-common\"\napt_refused = \"x\"\n")
                .unwrap();
        assert_eq!(derived.python["colcon"].module(), "colcon_common");

        // A system entry mapping no manager at all is rejected.
        let unmapped = SdkIndex::parse("[system.x]\nwhy=\"w\"\n").unwrap();
        assert!(
            unmapped
                .validate()
                .unwrap_err()
                .to_string()
                .contains("no package manager"),
        );

        // issue 0487 — a MULTI-FIELD `[system.*]` probe is ACCEPTED, and this
        // assertion inverted with it. The old rule was "exactly one"; 0487 made
        // it "at least one" because probes are OR-ed (see `run_probe`), which is
        // what let libgcrypt read as missing on Arch when only one of its
        // spellings matched. libgcrypt genuinely needs both spellings (Arch
        // ships the `.pc` and no `libgcrypt-config`; Ubuntu 22.04 ships the
        // script and no `.pc`), so either probe ALONE is a false negative on one
        // of the two distros. Declaring both is now the answer, not an error.
        let multi_probe = SdkIndex::parse(
            "[system.x]\napt=[\"x\"]\ncheck = { cmd = \"x\", sharedlib = \"libx.so\" }\n",
        )
        .unwrap();
        assert!(
            multi_probe.validate().is_ok(),
            "issue 0487: [system.*].check ORs its probes, so two fields is valid",
        );

        // A `[system.*]` probe declaring NO field at all is still rejected —
        // the rule relaxed to at-least-one, not to zero.
        let no_probe = SdkIndex::parse("[system.x]\napt=[\"x\"]\ncheck = { }\n").unwrap();
        assert!(
            no_probe
                .validate()
                .unwrap_err()
                .to_string()
                .contains("at least one"),
        );

        // ...but the OTHER kinds still take exactly one, and 0487 did not touch
        // them. Kept as a rejection case so relaxing `[system.*]` cannot quietly
        // relax these too — the coverage this test would otherwise have lost.
        let ambiguous_tool = SdkIndex::parse(
            "[rust.cargo-tool.t]\ncrate = \"cargo-x\"\ncheck = { cmd = \"x\", sharedlib = \"libx.so\" }\n",
        )
        .unwrap();
        assert!(
            ambiguous_tool
                .validate()
                .unwrap_err()
                .to_string()
                .contains("exactly one"),
        );

        // A target referencing an undefined toolchain alias is rejected.
        let bad_tc = SdkIndex::parse(
            "[rust.target.t]\ntriple=\"thumbv7m-none-eabi\"\ntoolchain=\"ghost\"\n",
        )
        .unwrap();
        assert!(
            bad_tc
                .validate()
                .unwrap_err()
                .to_string()
                .contains("undefined toolchain alias 'ghost'"),
        );
    }

    /// phase-435 W3 — a ROS package name DERIVES, and the default is humble.
    ///
    /// The context is CONSTRUCTED here rather than read from the environment,
    /// which is the point of it being a struct: the derivation is a pure
    /// function of its inputs, so this test needs no `set_var` — a
    /// process-global that leaks between parallel tests (issue 1101).
    /// Issue 1483 — a source's python dependency is upstream's: keyed by its
    /// rosdep key, its apt name is the SNAPSHOT's answer, never authored.
    #[test]
    fn a_source_python_dep_takes_its_apt_name_from_the_snapshot() {
        let idx = SdkIndex::parse(
            "[source.rosidl]\nversion = \"v1\"\n\
             [source.rosidl.python.python3-lark-parser]\n\
             from = \"rosidl_parser/package.xml\"\npip = \"lark\"\n\
             [source.rosidl.python.python3-unmapped]\n\
             from = \"rosidl_parser/package.xml\"\npip = \"unmapped\"\n",
        )
        .unwrap();
        idx.validate().unwrap();
        let snap = crate::orchestration::rosdep_snapshot::RosdepSnapshot::parse(
            "[key.python3-lark-parser]\napt = [\"python3-lark\"]\n",
        )
        .unwrap();
        let layer = idx.python_layer(Some(&snap));
        let lark = &layer.iter().find(|(a, _)| a == "lark").unwrap().1;
        assert_eq!(
            lark.apt_packages(Some("jammy")),
            ["python3-lark".to_string()]
        );
        assert_eq!(lark.rosdep.as_deref(), Some("python3-lark-parser"));
        assert!(lark.apt_refused.is_none());
        let unmapped = &layer.iter().find(|(a, _)| a == "unmapped").unwrap().1;
        assert!(
            unmapped.apt.is_empty() && unmapped.apt_refused.is_some(),
            "a key the snapshot does not map falls to pip, with the reason"
        );
    }

    #[test]
    fn a_source_python_dep_is_refused_when_it_says_two_things() {
        let bad_key = "[source.s]\nversion = \"v\"\n[source.s.python.empy]\n\
                       from = \"p.xml\"\npip = \"empy\"\n";
        assert!(
            SdkIndex::parse(bad_key).unwrap().validate().is_err(),
            "a key that is not a rosdep python key"
        );
        let no_why = "[source.s]\nversion = \"v\"\n[source.s.python.python3-empy]\n\
                      from = \"p.xml\"\npip = \"empy\"\nversion = \"3.3.4\"\n";
        assert!(
            SdkIndex::parse(no_why).unwrap().validate().is_err(),
            "our constraint with no reason"
        );
        let twice = "[python.em]\npip = \"empy\"\nmodule = \"em\"\napt_refused = \"x\"\n\
                     [source.s]\nversion = \"v\"\n[source.s.python.python3-empy]\n\
                     from = \"p.xml\"\npip = \"empy\"\nmodule = \"em\"\n";
        assert!(
            SdkIndex::parse(twice).unwrap().validate().is_err(),
            "one import declared as ours and as upstream's"
        );
    }

    #[test]
    fn a_ros_package_derives_its_os_name() {
        let dep = PrereqDep {
            ros_package: vec!["rmw_zenoh_cpp".to_string()],
            ..PrereqDep::default()
        };
        let jazzy = PrereqContext {
            ros_distro: "jazzy".to_string(),
            os_release: None,
        };
        assert_eq!(dep.packages_for("apt", &jazzy), ["ros-jazzy-rmw-zenoh-cpp"]);

        // Underscores become dashes; the ROS name keeps them.
        assert_eq!(
            jazzy.ros_os_package("apt", "example_interfaces").as_deref(),
            Some("ros-jazzy-example-interfaces")
        );

        // Not packaged that way elsewhere. `None` is the honest answer, and the
        // AUR pattern stays out until someone verifies it (RFC-0062 A4).
        for mgr in ["pacman", "dnf", "brew"] {
            assert!(dep.packages_for(mgr, &jazzy).is_empty(), "{mgr}");
        }

        // An explicit list WINS — the escape hatch for a rename or a split.
        let pinned = PrereqDep {
            ros_package: vec!["rmw_zenoh_cpp".to_string()],
            apt: vec!["ros-humble-rmw-zenoh-cpp-legacy".to_string()].into(),
            ..PrereqDep::default()
        };
        assert_eq!(
            pinned.packages_for("apt", &jazzy),
            ["ros-humble-rmw-zenoh-cpp-legacy"]
        );

        // A key with neither derives nothing, rather than an empty name.
        let plain = PrereqDep {
            apt: vec!["doxygen".to_string()].into(),
            ..PrereqDep::default()
        };
        assert_eq!(plain.packages_for("apt", &jazzy), ["doxygen"]);
    }

    /// The default is humble, and a blank `$ROS_DISTRO` is not a distro.
    #[test]
    fn an_absent_ros_distro_defaults_to_humble() {
        assert_eq!(PrereqContext::DEFAULT_ROS_DISTRO, "humble");
        let ctx = PrereqContext {
            ros_distro: PrereqContext::DEFAULT_ROS_DISTRO.to_string(),
            os_release: None,
        };
        assert_eq!(
            ctx.ros_os_package("apt", "rmw_zenoh_cpp").as_deref(),
            Some("ros-humble-rmw-zenoh-cpp")
        );
    }

    /// The real index's parametric row resolves, so this is not a test about a
    /// fixture that no longer matches what ships.
    #[test]
    fn the_shipped_zenoh_prereq_is_parametric() {
        let idx = SdkIndex::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml"),
        )
        .expect("load nros-sdk-index.toml");
        let dep = idx
            .prereqs()
            .get("ros-rmw-zenoh-cpp")
            .cloned()
            .expect("[prereq.ros-rmw-zenoh-cpp]");
        assert_eq!(
            dep.ros_package,
            ["rmw_zenoh_cpp", "zenoh_cpp_vendor"],
            "the shipped row must name the router AND the libzenohc it links, so \
             apt upgrades them as a pair (issue 1853; phase-435 W3)"
        );
        assert!(
            dep.packages_declared("apt").is_empty(),
            "a literal apt name beside `ros_package` would override the derivation"
        );
        let iron = PrereqContext {
            ros_distro: "iron".to_string(),
            os_release: None,
        };
        assert_eq!(
            dep.packages_for("apt", &iron),
            ["ros-iron-rmw-zenoh-cpp", "ros-iron-zenoh-cpp-vendor"]
        );
    }

    /// phase-447 D2 — the flat spelling is unchanged, and a per-release table
    /// overrides exactly the release it names.
    #[test]
    fn manager_packages_take_a_per_release_override() {
        let idx = SdkIndex::parse(
            "[prereq.flat]\napt = [\"libx1\"]\n\
             [prereq.libssl3]\napt = { default = [\"libssl3\"], noble = [\"libssl3t64\"] }\n\
             [prereq.gone]\napt = { jammy = [\"libpython3.10\"], noble = [] }\n",
        )
        .unwrap();
        let ctx = |r: Option<&str>| PrereqContext {
            ros_distro: "humble".into(),
            os_release: r.map(str::to_string),
        };
        let ssl = &idx.prereq["libssl3"];
        assert_eq!(ssl.packages_for("apt", &ctx(Some("jammy"))), ["libssl3"]);
        assert_eq!(ssl.packages_for("apt", &ctx(Some("noble"))), ["libssl3t64"]);
        assert_eq!(ssl.packages_for("apt", &ctx(None)), ["libssl3"]);
        assert_eq!(
            ssl.packages_declared("apt"),
            ["libssl3"],
            "the every-release list"
        );

        let flat = &idx.prereq["flat"];
        for r in [None, Some("jammy"), Some("noble")] {
            assert_eq!(
                flat.packages_for("apt", &ctx(r)),
                ["libx1"],
                "flat = every release"
            );
        }

        // An explicit empty list is "not packaged there" — and is distinct from
        // a release the table does not name at all.
        let gone = idx.prereq["gone"].manager_packages("apt").unwrap();
        assert_eq!(gone.named_for(Some("noble")), Some(&[][..]));
        assert_eq!(gone.named_for(Some("oracular")), None);
        assert_eq!(gone.named_for(Some("default")), None);
        assert!(
            idx.prereq["gone"]
                .packages_for("apt", &ctx(Some("noble")))
                .is_empty()
        );
    }

    #[test]
    fn os_release_key_prefers_the_codename() {
        assert_eq!(
            os_release_key("ID=ubuntu\nVERSION_ID=\"24.04\"\nVERSION_CODENAME=noble\n").as_deref(),
            Some("noble")
        );
        assert_eq!(
            os_release_key("ID=fedora\nVERSION_ID=40\nVERSION_CODENAME=\"\"\n").as_deref(),
            Some("40")
        );
        assert_eq!(os_release_key("ID=arch\nBUILD_ID=rolling\n"), None);
    }

    #[test]
    fn a_release_key_must_look_like_one() {
        let bad = SdkIndex::parse("[prereq.x]\napt = { Noble = [\"x\"] }\n").unwrap();
        let err = format!("{:#}", bad.validate().unwrap_err());
        assert!(err.contains("not a release name"), "{err}");
        let ok = SdkIndex::parse("[prereq.x]\napt = { default = [\"x\"], \"24.04\" = [\"y\"] }\n");
        ok.unwrap().validate().unwrap();
    }

    /// phase-447 D1 — a floor's SHAPE is refused at load when it cannot mean
    /// anything; its PRESENCE is `check-dist-floors`' job.
    #[test]
    fn dist_floor_shape_is_validated_per_host() {
        let with = |host: &str, floor: &str| {
            SdkIndex::parse(&format!(
                "[tool.t]\nversion=\"1\"\ndist.{host}={{url=\"u\",sha256=\"h\",floor={floor}}}\n"
            ))
            .unwrap()
            .validate()
        };
        with("linux-x86_64", "{glibc=\"2.35\",glibcxx=\"3.4.30\"}").unwrap();
        with("macos-arm64", "{macos=\"11.0\"}").unwrap();
        with("linux-x86_64", "{none=\"static musl\"}").unwrap();
        for (host, floor, why) in [
            ("linux-x86_64", "{macos=\"11.0\"}", "cannot apply"),
            ("macos-arm64", "{glibc=\"2.35\"}", "cannot apply"),
            ("linux-x86_64", "{}", "says nothing"),
            ("linux-x86_64", "{none=\" \"}", "WHY"),
            ("linux-x86_64", "{none=\"x\",glibc=\"2.17\"}", "excludes"),
            ("linux-x86_64", "{glibc=\"2.35-ubuntu\"}", "dotted version"),
        ] {
            let err = format!("{:#}", with(host, floor).unwrap_err());
            assert!(err.contains(why), "{host} {floor}: {err}");
        }
    }

    /// The parse step resolves `system` so the planner, handed one tool, can
    /// read the prereq rows the floor's soname half needs.
    #[test]
    fn parse_resolves_tool_system_deps() {
        let idx = SdkIndex::parse(
            "[prereq.libz1]\napt=[\"zlib1g\"]\n[tool.t]\nversion=\"1\"\nsystem=[\"libz1\"]\n",
        )
        .unwrap();
        let deps = &idx.tool["t"].system_deps;
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].0, "libz1");
        assert_eq!(deps[0].1.packages_declared("apt"), ["zlib1g"]);
    }

    #[test]
    fn host_key_is_os_dash_arch() {
        let k = host_key();
        assert!(k.contains('-'), "host key looks like <os>-<arch>: {k}");
        assert!(!k.contains("aarch64"), "arch normalized to arm64: {k}");
    }
}

#[cfg(test)]
mod prereq_tests {
    use super::*;

    fn idx(body: &str) -> SdkIndex {
        toml::from_str(body).expect("parses")
    }

    /// W1 is additive: every existing `[system.*]` entry must reach consumers
    /// through `prereqs()` unchanged, with no field dropped. This is the wave's
    /// acceptance criterion, asserted rather than eyeballed.
    #[test]
    fn a_system_entry_survives_the_alias_intact() {
        let i = idx(r#"
            [system.libslirp]
            why = "runtime dep of the qemu dist"
            apt = ["libslirp0"]
            dnf = ["libslirp"]
            pacman = ["libslirp"]
            brew = ["libslirp"]
            check = { sharedlib = "libslirp.so.0" }
        "#);
        let p = i.prereqs();
        let d = p.get("libslirp").expect("aliased into the prereq table");
        assert_eq!(d.provider, Provider::System, "the default and the alias");
        assert_eq!(d.provider_chain(), vec![Provider::System]);
        assert_eq!(d.why.as_deref(), Some("runtime dep of the qemu dist"));
        // These names carry no placeholder, so any context resolves them the
        // same way — `packages_declared` is what the assertion is about.
        assert_eq!(d.packages_declared("apt"), ["libslirp0"]);
        assert_eq!(d.packages_declared("dnf"), ["libslirp"]);
        assert_eq!(d.packages_declared("pacman"), ["libslirp"]);
        assert_eq!(d.packages_declared("brew"), ["libslirp"]);
        assert_eq!(
            d.check.as_ref().and_then(|c| c.sharedlib.as_deref()),
            Some("libslirp.so.0"),
            "the probe is the half that makes a miss diagnosable"
        );
        assert!(d.packages_declared("zypper").is_empty(), "unmapped manager");
    }

    /// A key in both tables is a migration in progress, and the NEW entry is
    /// the intended one. W4 adds the gate that makes the overlap illegal once
    /// it should no longer exist.
    #[test]
    fn a_prereq_entry_wins_over_the_system_alias() {
        let i = idx(r#"
            [system.genromfs]
            why = "old"
            apt = ["genromfs"]

            [prereq.genromfs]
            why = "new"
            providers = ["system", "source"]
            apt = ["genromfs"]
            source = "genromfs"
        "#);
        let p = i.prereqs();
        assert_eq!(p.len(), 1, "one key, not two");
        let d = &p["genromfs"];
        assert_eq!(d.why.as_deref(), Some("new"));
        assert_eq!(
            d.provider_chain(),
            vec![Provider::System, Provider::Source],
            "ordered preference: prefer the OS package, build if absent"
        );
        assert_eq!(d.source.as_deref(), Some("genromfs"));
    }

    /// The common entry writes neither `provider` nor `providers`.
    #[test]
    fn the_default_provider_is_system_and_the_chain_is_never_empty() {
        let i = idx("[prereq.parallel]\napt = [\"parallel\"]\n");
        let d = &i.prereqs()["parallel"];
        assert_eq!(d.provider, Provider::System);
        assert_eq!(d.provider_chain(), vec![Provider::System]);
    }

    /// The non-system providers parse. They install nothing yet — W2 gives
    /// them probes — but the schema must already carry them, or `[prereq.*]`
    /// is just `[system.*]` renamed.
    #[test]
    fn every_provider_parses() {
        let i = idx(r#"
            [prereq.qemu]
            provider = "sdk"
            [prereq.freertos-kernel]
            provider = "submodule"
            [prereq.sccache]
            provider = "source"
        "#);
        let p = i.prereqs();
        assert_eq!(p["qemu"].provider, Provider::Sdk);
        assert_eq!(p["freertos-kernel"].provider, Provider::Submodule);
        assert_eq!(p["sccache"].provider, Provider::Source);
    }

    /// `deny_unknown_fields` is load-bearing: a mistyped key must be an error,
    /// not a silently ignored declaration — the same reasoning `[image.*]`
    /// gives, and the failure mode this whole RFC exists to delete.
    #[test]
    fn a_mistyped_field_is_an_error() {
        let e = toml::from_str::<SdkIndex>("[prereq.x]\naptt = [\"y\"]\n");
        assert!(e.is_err(), "a typo must not parse as an empty entry");
    }

    // ---- phase-404 W1: version constraints ----

    /// Real `--version` output from the tools this index pins, captured on a
    /// 22.04 host. A synthetic string would prove the parser handles the string
    /// I imagined rather than the ones tools print.
    #[test]
    fn the_version_scan_reads_what_these_tools_actually_print() {
        let cases = [
            (
                "Open On-Chip Debugger 0.12.0-g9ea7f3d (2026-08-30-10:21)",
                "0.12.0",
            ),
            ("QEMU emulator version 11.0.0", "11.0.0"),
            (
                "GNU gdb (Arm GNU Toolchain 13.2.rel1 (Build arm-13.7)) 13.2.90.20231008-git",
                "13.2",
            ),
            (
                "arm-none-eabi-gcc (Arm GNU Toolchain 13.2.rel1 (Build arm-13.7)) 13.2.1 20231009",
                "13.2",
            ),
            ("sccache 0.17.0", "0.17.0"),
        ];
        for (out, want) in cases {
            assert_eq!(
                extract_version(out, None).as_deref(),
                Some(want),
                "parsing {out:?}"
            );
        }
    }

    #[test]
    fn a_version_needs_a_dot_so_a_bare_year_is_not_one() {
        // `genromfs 0.5.2` style is fine; a lone build number must not win.
        assert_eq!(
            extract_version("build 20231009 v1.2", None).as_deref(),
            Some("1.2")
        );
        assert_eq!(extract_version("no version here", None), None);
        // Trailing punctuation is not part of the token.
        assert_eq!(
            extract_version("version 1.2.", None).as_deref(),
            Some("1.2")
        );
    }

    #[test]
    fn the_after_marker_picks_a_later_token() {
        let out = "Foo 1.0 built against Bar 2.5";
        assert_eq!(extract_version(out, None).as_deref(), Some("1.0"));
        assert_eq!(extract_version(out, Some("Bar")).as_deref(), Some("2.5"));
    }

    #[test]
    fn min_is_a_floor_and_missing_components_are_zero() {
        let c = VersionConstraint {
            min: Some("0.12".into()),
            ..Default::default()
        };
        assert!(version_satisfies("0.12.0", &c), "0.12.0 meets a 0.12 floor");
        assert!(version_satisfies("0.13.1", &c));
        assert!(
            !version_satisfies("0.11.0", &c),
            "22.04's openocd must NOT satisfy"
        );
        // Numeric, not lexicographic: the bug a string compare would have.
        let c10 = VersionConstraint {
            min: Some("1.9".into()),
            ..Default::default()
        };
        assert!(version_satisfies("1.10", &c10), "1.10 > 1.9 numerically");
    }

    /// `exact` compares only the components it names, so a pin that is a
    /// CONTRACT (cyclonedds must be what ROS ships — issue 0507) accepts patch
    /// releases of that line and rejects the next minor, which `min` would have
    /// silently allowed.
    #[test]
    fn exact_pins_a_line_and_rejects_the_next_one() {
        let c = VersionConstraint {
            exact: Some("0.10".into()),
            ..Default::default()
        };
        assert!(version_satisfies("0.10.5", &c));
        assert!(version_satisfies("0.10.0", &c));
        assert!(
            !version_satisfies("0.11.0", &c),
            "the next minor breaks the contract"
        );
        assert!(!version_satisfies("0.9.9", &c));
    }

    #[test]
    fn no_constraint_is_satisfied_by_anything() {
        assert!(version_satisfies("0.0.1", &VersionConstraint::default()));
    }
}
