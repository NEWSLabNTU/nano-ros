//! Stage 4 — one generated cargo settings file per image (RFC-0098 D1/D7,
//! phase-445 W4).
//!
//! ## What this replaces
//!
//! A cargo image used to reach its settings through THREE carriers, none of
//! them the image's own:
//!
//! | setting | old carrier |
//! | --- | --- |
//! | board link flags, `[unstable] build-std`, `CC_<triple>` | a TRACKED `<ws>/.cargo/config.toml`, hand-mirrored from the descriptor (and disagreeing with it) |
//! | the rustc triple | `--target` on the command line, from the descriptor or the fixture row |
//! | the entity facts (`NROS_DECLARED_*`) | the process environment of one invocation |
//! | in-repo `[patch.crates-io]` rows | sync's managed block in that same tracked config |
//!
//! Now every one of them lands in `build/<coord>/<entry>/nros-cargo.toml`, and
//! stage 5 hands cargo that file with `--config`. Nothing generated sits beside
//! a package, and the working directory stops carrying information.
//!
//! ## One file per IMAGE, not per coordinate
//!
//! RFC-0098 D1 writes `build/<image>/nros-cargo.toml` and phase-445 W4 writes
//! `build/<coord>/nros-cargo.toml`. They are not the same place, and only the
//! first is right: a coordinate is SHARED by images (`examples/workspaces/rust`
//! puts nine native images in `build/posix-zenoh/`), while the entity facts
//! differ per image — the whole point of D7. So the file sits in the image's own
//! entry directory, `build/<coord>/<entry>/`, beside the entry's `Cargo.toml`.
//!
//! ## Relative paths resolve against the file's GRANDPARENT
//!
//! Measured on cargo 1.98.1: for `--config <dir>/<sub>/x.toml`, a relative
//! `[build] target-dir`, a `relative = true` `[env]` value and a `[patch]`
//! `path` all resolve against `<dir>` — the parent of the directory holding the
//! file, exactly as cargo treats `<dir>/.cargo/config.toml`. So every relative
//! path written here is relative to [`base_dir`], `build/<coord>/`, and never to
//! the file's own directory. Getting this wrong is silent: a `target-dir` one
//! level off is still a directory cargo will happily create.
//!
//! Relative, not absolute, for the reason every generated file here is (W3.c):
//! byte-identical across checkouts.
//!
//! ## What does NOT go here
//!
//! A value the CALLER sets in the process environment. Cargo's `[env]` does not
//! override an already-set variable unless `force = true`, and this file never
//! adds `force` — so a lane front-end (a fixture row's `env`) outranks it, which
//! is RFC-0049's ladder: board < app < lane. A descriptor that itself says
//! `force = true` keeps it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

use super::paths::relative_or_err;

/// The settings file's name, inside the image's entry directory.
pub const FILE_NAME: &str = "nros-cargo.toml";

/// The knob row that selects the compact log format (RFC-0145).
const COMPACT_LOG_ENV: &str = "NROS_LOG_FORMAT";

/// The link argument a compact-log image needs: a GNU build-id note, which its
/// records name the ELF by (RFC-0145 D5).
pub const COMPACT_LOG_LINK_ARG: &str = "link-arg=--build-id=md5";

/// Everything the settings file states, assembled by the caller.
#[derive(Debug, Clone, Default)]
pub struct CargoConfigSpec {
    /// `[image.<id>]`, for the header.
    pub image_id: String,
    /// Board as authored, for the header.
    pub board: String,
    /// The descriptor's `cargo_config` template, verbatim (with `${workspace}`).
    pub cargo_config: Option<String>,
    /// The triple the descriptor pins — stated or inferred from its template
    /// (issue 0951). Written as `[build] target` when the template has no
    /// `[build]` of its own.
    pub target: Option<String>,
    /// The nano-ros checkout — what `${workspace}` means.
    pub nano_ros_root: PathBuf,
    /// The user's workspace root, handed to the pkg-index as
    /// `NROS_WORKSPACE_ROOT` so the entry's `nros::main!` finds the bringup
    /// however the entry was reached.
    pub workspace: PathBuf,
    /// The per-image cargo target directory.
    pub target_dir: PathBuf,
    /// `[env]` rows: the entity facts and any derived pool knobs. Plain values,
    /// never `force`d.
    pub env: BTreeMap<String, String>,
    /// `[env]` rows whose value is a PATH (a board descriptor, a platform
    /// source tree). Written `{ value = "<rel>", relative = true }` against
    /// [`base_dir`], so cargo hands a build script an absolute path whatever its
    /// working directory, and the file itself stays checkout-independent. A
    /// key present in both maps takes this one.
    pub path_env: BTreeMap<String, PathBuf>,
    /// `[patch.crates-io]`: crate name → absolute crate root. The descriptor's
    /// own `[patch]` rows are merged in by [`render`].
    pub patches: BTreeMap<String, PathBuf>,
    /// The cargo `runner` for the board's triple, rendered from the
    /// descriptor's `[board.run.qemu]` (phase-528 W2) — so `cargo run
    /// --config <this file>` boots a QEMU board. The descriptor no longer
    /// states one in its `cargo_config`.
    pub runner: Option<String>,
    /// `[env]` rows written `force = true`: the image's arch C flags
    /// ([`arch_cflags_env`], issue 2692), which already hold whatever user
    /// value cc-rs would have read, merged, so forcing loses nothing.
    pub forced_env: BTreeMap<String, String>,
    /// The retypable command for the header, when it is not the default
    /// "build the `Cargo.toml` beside this file" (a single-package example's
    /// manifest is the package's own, not one under `build/`).
    pub build_hint: Option<String>,
    // GitHub #7712.
    /// The image's declared `opt_level`, put over every profile it may build
    /// at ([`nros_cargo_profile::profile_overrides`]). `None` writes nothing.
    pub opt_level: Option<nros_cargo_profile::OptLevel>,
}

/// Issue 2692 — the image's `[arch.*]` profile as `CFLAGS_<triple>` /
/// `CXXFLAGS_<triple>` rows, the ONE carrier every cc-rs build of the image's
/// triple reads, whichever crate it is in (`nros_board_build::arch_flags::
/// arch_cflags_rows` holds the merge rule). `platform` is the descriptor's
/// platform name (`freertos`, `nuttx`, …), `nano_ros_root` the tree whose
/// `packages/platform` and `config` hold the descriptors (a checkout or an
/// installed SDK root).
///
/// When a user value is merged, says so on stderr naming both, and only then:
/// the common case stays quiet.
pub fn arch_cflags_env(
    nano_ros_root: &Path,
    platform: &str,
    target: Option<&str>,
    who: &str,
) -> Result<BTreeMap<String, String>, String> {
    arch_cflags_env_with(nano_ros_root, platform, target, who, &BTreeMap::new())
}

/// [`arch_cflags_env`], with the board's own `[env]` rows (`board`) for the
/// arch keys merged between the profile and the caller's value.
fn arch_cflags_env_with(
    nano_ros_root: &Path,
    platform: &str,
    target: Option<&str>,
    who: &str,
    board: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let Some(target) = target else {
        return Ok(BTreeMap::new());
    };
    let roots: Vec<PathBuf> = ["packages/platform", "config"]
        .iter()
        .map(|r| nano_ros_root.join(r))
        .filter(|d| d.is_dir())
        .collect();
    if roots.is_empty() {
        return Ok(BTreeMap::new());
    }
    let shell = |k: &str| std::env::var(k).ok();
    let env = |k: &str| board_then_caller(k, target, board, &shell);
    let rows = nros_board_build::arch_flags::arch_cflags_rows(&roots, platform, target, &env)?;
    let mut out = BTreeMap::new();
    for r in rows {
        if let Some((var, user)) = &r.merged {
            eprintln!(
                "{who}: {} is the image's arch profile followed by your {var} \
                 (`{user}`): `{}`",
                r.key, r.value
            );
        }
        out.insert(r.key, r.value);
    }
    Ok(out)
}

/// [`arch_cflags_env`] for a board descriptor: its platform and triple.
///
/// The descriptor's own `cargo_config` `[env]` row for an arch C-flag key
/// (`CFLAGS_<triple>`) is merged too, after the profile and before the
/// caller's value. The arch rows are written `force`d, so a descriptor row
/// left out of the merge was REPLACED, not added to: the TI Arm Clang board's
/// `--target=arm-ti-none-eabihf` (tiarmclang refuses cc-rs's own
/// `--target=armv7r-none-eabihf` for vendor `ti`) never reached cc-rs, and no
/// TI image built.
// GitHub #6748.
pub fn arch_cflags_env_for(
    nano_ros_root: &Path,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    who: &str,
) -> Result<BTreeMap<String, String>, String> {
    let board_rows = descriptor_env_rows(descriptor.cargo_config.as_deref());
    arch_cflags_env_with(
        nano_ros_root,
        descriptor
            .platform
            .platform_feature()
            .trim_start_matches("platform-"),
        descriptor.target.as_deref(),
        who,
        &board_rows,
    )
}

/// The value the arch merge appends after the profile for variable `k`: for
/// an arch key the board states (`CFLAGS_<triple>`), the board's row and then
/// the caller's (the first of cc-rs's own lookup chain the caller sets), so a
/// caller's flag still comes last and wins; for any other variable, the
/// caller's alone.
fn board_then_caller(
    k: &str,
    target: &str,
    board: &BTreeMap<String, String>,
    shell: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let nonempty = |v: Option<String>| v.filter(|x| !x.trim().is_empty());
    let Some(b) = nonempty(board.get(k).cloned()) else {
        return shell(k);
    };
    let kind = k.split('_').next().unwrap_or(k);
    let caller = [
        k.to_string(),
        format!("{kind}_{target}"),
        format!("TARGET_{kind}"),
        kind.to_string(),
    ]
    .iter()
    .find_map(|v| nonempty(shell(v)));
    Some(match caller {
        Some(c) => format!("{} {}", b.trim(), c.trim()),
        None => b.trim().to_string(),
    })
}

/// A descriptor `cargo_config`'s `[env]` rows, as plain values: a string
/// row, or a table row's `value`.
fn descriptor_env_rows(cargo_config: Option<&str>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(doc) = cargo_config.and_then(|c| c.parse::<toml::Table>().ok()) else {
        return out;
    };
    let Some(env) = doc.get("env").and_then(toml::Value::as_table) else {
        return out;
    };
    for (k, v) in env {
        let value = match v {
            toml::Value::String(s) => Some(s.clone()),
            toml::Value::Table(t) => t.get("value").and_then(|x| x.as_str()).map(str::to_string),
            _ => None,
        };
        if let Some(value) = value {
            out.insert(k.clone(), value);
        }
    }
    out
}

/// The directory cargo resolves this file's relative paths against.
///
/// See the module docs: the GRANDPARENT of the file, not its parent.
#[must_use]
pub fn base_dir(config_path: &Path) -> Option<&Path> {
    config_path.parent()?.parent()
}

/// Render the settings file that will be written to `config_path`.
pub fn render(spec: &CargoConfigSpec, config_path: &Path) -> Result<String, String> {
    let base = base_dir(config_path).ok_or_else(|| {
        format!(
            "{} has no grandparent directory to resolve relative paths against",
            config_path.display()
        )
    })?;
    let rel = |to: &Path| relative_or_err(base, to);
    // Issue 2322 — a `[patch]` row is a crate cargo hashes into `-C metadata`,
    // so a workspace crate (`generated/<msg>`) is reached through the entry's
    // link, like the manifest's own path deps. The file sits IN the entry dir.
    let entry_dir = config_path.parent().unwrap_or(base);
    let dep = |to: &Path| rel(&super::paths::through_ws_link(entry_dir, to));

    // RFC-0144 D2 -- a dynamic image's link driver, written beside this file
    // by [`write`].
    let zig_link = rel(&zig_link_path(config_path))?;
    let mut doc: DocumentMut = match &spec.cargo_config {
        Some(raw) => {
            expand_env_tokens(&raw.replace(ZIG_LINK_TOKEN, &zig_link), &spec.board, |n| {
                std::env::var(n).ok()
            })?
            .parse()
            .map_err(|e| {
                format!(
                    "board `{}`: its descriptor's `cargo_config` does not parse: {e}",
                    spec.board
                )
            })?
        }
        None => DocumentMut::new(),
    };

    // ---- the descriptor's own `[patch]` rows, lifted out and merged ---------
    let mut patches: BTreeMap<String, String> = BTreeMap::new();
    if let Some(Item::Table(patch)) = doc.as_table_mut().remove("patch") {
        for (_registry, rows) in patch.iter() {
            let Some(rows) = rows.as_table_like() else {
                continue;
            };
            for (name, row) in rows.iter() {
                let Some(path) = row
                    .as_table_like()
                    .and_then(|t| t.get("path"))
                    .and_then(Item::as_str)
                else {
                    continue;
                };
                patches.insert(name.to_string(), dep(&expand(path, &spec.nano_ros_root))?);
            }
        }
    }
    for (name, dir) in &spec.patches {
        patches.insert(name.clone(), dep(dir)?);
    }

    // ---- `${workspace}` everywhere else -------------------------------------
    for (key, item) in doc.as_table_mut().iter_mut() {
        resolve_placeholders(item, key.get() == "env", spec, base)?;
    }

    // ---- [build]: the triple and the per-image target dir -------------------
    let build = table(&mut doc, "build");
    // A stated target may be a PATH to the board's own target spec (the
    // nuttx-riscv board, phase-445); the triple it names is the file stem, and
    // that is what the pinned triple is compared against. The path itself is
    // written through unchanged — cargo needs the file, not the name.
    match (build.get("target").and_then(Item::as_str), &spec.target) {
        (Some(stated), Some(pinned))
            if crate::orchestration::board_descriptor::triple_of_build_target(stated) != pinned =>
        {
            return Err(format!(
                "board `{}` states two triples: `[build] target = \"{stated}\"` in its \
                 `cargo_config` and `target = \"{pinned}\"`. One board has one triple; fix \
                 the descriptor.",
                spec.board
            ));
        }
        (None, Some(pinned)) => {
            build.insert("target", toml_edit::value(pinned.as_str()));
        }
        _ => {}
    }
    build.insert("target-dir", toml_edit::value(rel(&spec.target_dir)?));
    let triple = build
        .get("target")
        .and_then(Item::as_str)
        .map(|t| crate::orchestration::board_descriptor::triple_of_build_target(t).to_string());

    // ---- [target.<triple>] runner, from `[board.run]` -------------------------
    if let Some(runner) = &spec.runner {
        let Some(triple) = triple else {
            return Err(format!(
                "board `{}` states a QEMU launch in `[board.run.qemu]` but no triple, so \
                 there is no `[target.<triple>]` to give its cargo `runner`",
                spec.board
            ));
        };
        let targets = table(&mut doc, "target");
        targets.set_implicit(true);
        if !targets.contains_key(&triple) {
            targets.insert(&triple, Item::Table(Table::new()));
        }
        let t = targets
            .get_mut(&triple)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("board `{}`: `[target.{triple}]` is not a table", spec.board))?;
        t.insert("runner", toml_edit::value(runner.as_str()));
    }

    // ---- [env] ---------------------------------------------------------------
    let env = table(&mut doc, "env");
    let mut ws = InlineTable::new();
    ws.insert("value", rel(&spec.workspace)?.into());
    ws.insert("relative", true.into());
    env.insert("NROS_WORKSPACE_ROOT", Item::Value(Value::InlineTable(ws)));
    // #6202 — the nano-ros tree this image builds against, for a build
    // script that cannot find it by walking up: an out-of-tree board crate in
    // the user's repository (`nros_build_paths::try_repo_root`).
    let mut src = InlineTable::new();
    src.insert("value", rel(&spec.nano_ros_root)?.into());
    src.insert("relative", true.into());
    // Forced: `nros build` knows the tree, and an inherited value (a shell set
    // up for the CMake road, naming a sibling checkout or an older SDK) must
    // not win — no checkout sits above the crate to re-root it onto.
    src.insert("force", true.into());
    env.insert("NROS_SOURCE_DIR", Item::Value(Value::InlineTable(src)));
    // phase-581 W3 (RFC-0140 D5) — the merged configuration catalog `nros
    // configure` wrote for this workspace, so the knob ladder answers an
    // out-of-tree package's knob. A path, hence `relative = true`, and never a
    // `rerun-if-env-changed` (issue 0491): the ladder watches the file.
    let catalog = crate::knob_catalog::catalog_path(&spec.workspace);
    if catalog.is_file() {
        let mut row = InlineTable::new();
        row.insert("value", rel(&catalog)?.into());
        row.insert("relative", true.into());
        env.insert(
            crate::knob_catalog::CATALOG_ENV,
            Item::Value(Value::InlineTable(row)),
        );
    }
    // Issue 1820 — a caller row may restate a key the descriptor's own `[env]`
    // already holds (the cargo-leaf road hands the board facts back in as
    // `env`/`path_env`). Replacing the row used to drop the descriptor's
    // `force = true`, so a stale inherited `THREADX_CONFIG_DIR` beat the board
    // that declared it forced — and the image compiled another board's config.
    // The caller's value is written; an authored `force` survives it.
    for (k, v) in &spec.env {
        let forced = is_forced(env, k);
        if forced {
            let mut row = InlineTable::new();
            row.insert("value", v.as_str().into());
            row.insert("force", true.into());
            env.insert(k, Item::Value(Value::InlineTable(row)));
        } else {
            env.insert(k, toml_edit::value(v.as_str()));
        }
    }
    for (k, v) in &spec.forced_env {
        let mut row = InlineTable::new();
        row.insert("value", v.as_str().into());
        row.insert("force", true.into());
        env.insert(k, Item::Value(Value::InlineTable(row)));
    }
    for (k, p) in &spec.path_env {
        let forced = is_forced(env, k);
        let mut row = InlineTable::new();
        row.insert("value", rel(p)?.into());
        row.insert("relative", true.into());
        if forced {
            row.insert("force", true.into());
        }
        env.insert(k, Item::Value(Value::InlineTable(row)));
    }

    // ---- a compact-log image's build-id note (RFC-0145 D5) ---------------------
    //
    // A compact record names its ELF by the first bytes of the image's GNU
    // build-id, so a compact image links with `--build-id`; a text image does
    // not, and its loadable bytes stay what they were before the compact format
    // existed. Keyed on the image's own `log.format` row: an exported
    // `NROS_LOG_FORMAT=compact` reaches the build without this flag, and the
    // board's linker script stops that link naming `--build-id`.
    let compact = env
        .get(COMPACT_LOG_ENV)
        .and_then(|i| {
            i.as_str().or_else(|| {
                i.as_inline_table()
                    .and_then(|t| t.get("value"))
                    .and_then(Value::as_str)
            })
        })
        .is_some_and(|v| v.trim() == "compact");
    if compact {
        let triple = doc
            .get("build")
            .and_then(|b| b.get("target"))
            .and_then(Item::as_str)
            .map(|t| crate::orchestration::board_descriptor::triple_of_build_target(t).to_string())
            .ok_or_else(|| {
                format!(
                    "image `{}`: `log.format = \"compact\"` links with `--build-id`, which \
                     goes on the board's `[target.<triple>]`, and board `{}` states no triple",
                    spec.image_id, spec.board
                )
            })?;
        let targets = table(&mut doc, "target");
        targets.set_implicit(true);
        if !targets.contains_key(&triple) {
            targets.insert(&triple, Item::Table(Table::new()));
        }
        let t = targets
            .get_mut(&triple)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("board `{}`: `[target.{triple}]` is not a table", spec.board))?;
        let flags = t
            .entry("rustflags")
            .or_insert(toml_edit::value(toml_edit::Array::new()))
            .as_array_mut()
            .ok_or_else(|| {
                format!(
                    "board `{}`: `[target.{triple}] rustflags` is not an array",
                    spec.board
                )
            })?;
        if !flags.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.starts_with("link-arg=--build-id"))
        }) {
            flags.push("-C");
            flags.push(COMPACT_LOG_LINK_ARG);
        }
    }

    // ---- [profile.<nros preset>] ----------------------------------------------
    //
    // The named presets a build may ask for with `--profile` (`nros-minsizerel`
    // is every NuttX and FreeRTOS image's). cargo refuses an undefined profile,
    // and it finds a `[profile]` only in a manifest or in a config it DISCOVERS
    // from the working directory — which is why a cargo invocation used to have
    // to run from inside this checkout for `--profile nros-*` to work at all.
    // Carrying them here makes the working directory carry no build fact: a
    // copy-out example outside the checkout builds the same way. The table is
    // `nros-cargo-profile`'s, the ONE list the repo's own `.cargo/config.toml`
    // and root `Cargo.toml` are gated against; an identical `[profile]` from a
    // discovered config merges with this one key for key, so the two never
    // disagree.
    for preset in nros_cargo_profile::PRESETS {
        let mut t = Table::new();
        for s in preset.settings {
            let v: Value = nros_cargo_profile::toml_value(s).parse().map_err(|e| {
                format!(
                    "[profile.{}] {} = {}: {e}",
                    preset.name,
                    s.key,
                    nros_cargo_profile::toml_value(s)
                )
            })?;
            // A dotted key (`build-override.debug`) is a nested table.
            match s.key.split_once('.') {
                Some((head, leaf)) => {
                    let sub = t
                        .entry(head)
                        .or_insert_with(|| Item::Table(Table::new()))
                        .as_table_mut()
                        .ok_or_else(|| {
                            format!("[profile.{}] {head} is not a table", preset.name)
                        })?;
                    sub.insert(leaf, Item::Value(v));
                }
                None => {
                    t.insert(s.key, Item::Value(v));
                }
            }
        }
        let profile = table(&mut doc, "profile");
        profile.set_implicit(true);
        profile.insert(preset.name, Item::Table(t));
    }
    // The image's declared optimisation level, over every profile it may
    // build at (`dev` and `release` too, written only when it states one, so
    // an image that states none keeps a byte-identical file). The cmake and
    // west roads write the same rows from the same function into their
    // image-env file (`cmd::leaf_system::image_env_config`).
    for (name, s) in nros_cargo_profile::profile_overrides(spec.opt_level) {
        let v: Value = nros_cargo_profile::toml_value(&s)
            .parse()
            .map_err(|e| format!("[profile.{name}] {}: {e}", s.key))?;
        let profile = table(&mut doc, "profile");
        profile.set_implicit(true);
        let t = profile
            .entry(name)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("[profile.{name}] is not a table"))?;
        t.insert(s.key, Item::Value(v));
    }

    // ---- [patch.crates-io] ---------------------------------------------------
    if !patches.is_empty() {
        let mut rows = Table::new();
        for (name, path) in &patches {
            let mut t = InlineTable::new();
            t.insert("path", path.as_str().into());
            rows.insert(name, Item::Value(Value::InlineTable(t)));
        }
        let mut patch = Table::new();
        patch.set_implicit(true);
        patch.insert("crates-io", Item::Table(rows));
        doc.as_table_mut().insert("patch", Item::Table(patch));
    }

    let hint = spec.build_hint.clone().unwrap_or_else(|| {
        "cargo build --manifest-path <this dir>/Cargo.toml --config <this file>".to_string()
    });
    let hint: String = hint.lines().map(|l| format!("#   {l}\n")).collect();
    // RFC-0098 D1, phase-445 W4; the `[env]` precedence is RFC-0049.
    let mut out = format!(
        "# GENERATED by `nros build` / `nros configure` — DO NOT EDIT.\n\
         #\n\
         # Every cargo setting image `{image}` needs, in ONE file: the board's\n\
         # `cargo_config` (board `{board}`), this image's target dir, its entity\n\
         # facts and pool knobs as `[env]`, the in-repo `[patch]` rows and the\n\
         # nano-ros cargo profiles. Regenerated on every build; edit the board\n\
         # descriptor or the image.\n\
         #\n\
         # Build it yourself with:\n\
         {hint}\
         #\n\
         # Relative paths below resolve against this file's GRANDPARENT\n\
         # (the `build/` side of it), which is how cargo reads a `--config` file.\n\
         # `[env]` never uses `force`, so a value set in the calling environment\n\
         # wins (precedence: board < app < lane).\n\n",
        image = spec.image_id,
        board = spec.board,
    );
    out.push_str(doc.to_string().trim_start());
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Write the settings file, creating its directory; unchanged content is not
/// rewritten (the mtime treadmill — cargo re-reads config, and a touched file
/// is noise in every fixture signature that hashes the build tree).
pub fn write(spec: &CargoConfigSpec, config_path: &Path) -> Result<PathBuf, String> {
    let body = render(spec, config_path)?;
    if let Some(dir) = config_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    if spec
        .cargo_config
        .as_deref()
        .is_some_and(|c| c.contains(ZIG_LINK_TOKEN))
    {
        write_zig_link(&zig_link_path(config_path))?;
    }
    if std::fs::read_to_string(config_path).ok().as_deref() != Some(body.as_str()) {
        std::fs::write(config_path, &body)
            .map_err(|e| format!("writing {}: {e}", config_path.display()))?;
    }
    Ok(config_path.to_path_buf())
}

/// The placeholder a board's `[board.linux] dynamic_cargo_config` names its
/// link driver by (RFC-0144 D2).
pub const ZIG_LINK_TOKEN: &str = "${zig_link}";

/// The generated link driver's file name, beside the settings file.
pub const ZIG_LINK_FILE: &str = "nros-zig-link";

/// rustc's link line for zig's C driver. zig's driver refuses two spellings
/// rustc's aarch64 target emits, and both have an equivalent it takes: the
/// Cortex-A53 erratum fix as the compiler flag, and a whole-archive member as
/// a bare path. Everything else passes through, in order.
// RFC-0144 D2: measured with zig 0.17.1 -- `unsupported linker arg:
// --fix-cortex-a53-843419`, then the same for `-Wl,<path>.a`.
const ZIG_LINK_SCRIPT: &str = "#!/bin/sh\n\
# Generated by nros build: rustc's link line for zig's C driver.\n\
for a do\n\
  shift\n\
  case $a in\n\
    -Wl,--fix-cortex-a53-843419) set -- \"$@\" -mfix-cortex-a53-843419 ;;\n\
    -Wl,/*) set -- \"$@\" \"${a#-Wl,}\" ;;\n\
    *) set -- \"$@\" \"$a\" ;;\n\
  esac\n\
done\n\
exec zig-cc \"$@\"\n";

fn zig_link_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(ZIG_LINK_FILE)
}

fn write_zig_link(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::read_to_string(path).ok().as_deref() != Some(ZIG_LINK_SCRIPT) {
        std::fs::write(path, ZIG_LINK_SCRIPT)
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("making {} executable: {e}", path.display()))
}

/// #6044 -- the `${env:NAME}` token in a board descriptor's `cargo_config`.
const ENV_TOKEN_PREFIX: &str = "${env:";

/// #6044 -- replace every `${env:NAME}` in a descriptor's `cargo_config` with
/// the value of the environment variable `NAME`, as `lookup` reads it.
///
/// It is how a board over a vendor SDK the USER installs (TI's Processor SDK,
/// named by `TI_PSDK_RTOS_ROOT`) points cargo's side of the build at that SDK:
/// `${board_dir}` reaches only the board package and `${workspace}` only the
/// nano-ros tree. Resolved here, when an image's cargo settings are written,
/// and not when the catalog reads the descriptor: `nros board info` on a host
/// without the SDK must still load the board.
///
/// An unset or empty variable is REFUSED, naming it and the board, never
/// written as an empty string a build script would read as a path. The value
/// is escaped for a TOML basic string, as `${board_dir}`'s is: write the token
/// inside double quotes.
fn expand_env_tokens(
    text: &str,
    board: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    expand_env_tokens_as(text, board, lookup, true)
}

/// [`expand_env_tokens`] for a value already read OUT of the TOML (the cmake
/// road's `[env]` rows, `nros dev image board-facts`): the variable's value
/// is inserted as it is, with no TOML escaping.
pub(crate) fn expand_env_tokens_in_value(
    value: &str,
    board: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    expand_env_tokens_as(value, board, lookup, false)
}

fn expand_env_tokens_as(
    text: &str,
    board: &str,
    lookup: impl Fn(&str) -> Option<String>,
    toml_escape: bool,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(ENV_TOKEN_PREFIX) {
        out.push_str(&rest[..at]);
        let after = &rest[at + ENV_TOKEN_PREFIX.len()..];
        let Some(close) = after.find('}') else {
            return Err(format!(
                "board `{board}`: its descriptor's `cargo_config` has `{ENV_TOKEN_PREFIX}` with no \
                 closing `}}`. Write `${{env:NAME}}`."
            ));
        };
        let name = &after[..close];
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(format!(
                "board `{board}`: its descriptor's `cargo_config` names `${{env:{name}}}`, which \
                 is not an environment variable name (letters, digits and `_`, not starting \
                 with a digit)."
            ));
        }
        match lookup(name).filter(|v| !v.is_empty()) {
            Some(value) if toml_escape => {
                out.push_str(&value.replace('\\', "\\\\").replace('"', "\\\""));
            }
            Some(value) => out.push_str(&value),
            None => {
                return Err(format!(
                    "board `{board}`: its descriptor's `cargo_config` names `${{env:{name}}}`, \
                     and `{name}` is not set in this environment. Set it (the board needs it to \
                     find what it builds against, such as an SDK you installed) and build again."
                ));
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `${workspace}/x` → `<nano_ros_root>/x`.
fn expand(s: &str, nano_ros_root: &Path) -> PathBuf {
    match s.strip_prefix("${workspace}/") {
        Some(rest) => nano_ros_root.join(rest),
        None if s == "${workspace}" => nano_ros_root.to_path_buf(),
        None => PathBuf::from(s.replace("${workspace}", &nano_ros_root.display().to_string())),
    }
}

fn table<'a>(doc: &'a mut DocumentMut, key: &str) -> &'a mut Table {
    if !doc.as_table().contains_key(key) {
        doc.as_table_mut().insert(key, Item::Table(Table::new()));
    }
    doc.as_table_mut()
        .get_mut(key)
        .and_then(Item::as_table_mut)
        .expect("just inserted as a table")
}

/// Resolve `${workspace}` in a descriptor value.
///
/// `[env]` values become `{ value = "<rel>", relative = true }` — cargo then
/// absolutises them against [`base_dir`], so a build script sees a real path
/// whatever its own working directory is. Anywhere else (a rustflag, a runner)
/// there is no such mechanism: rustc and the linker run with cargo's working
/// directory, which this file does not control, so the path is written
/// ABSOLUTE. No shipped descriptor has one today; the rule is here so the first
/// one is correct rather than one level off.
fn resolve_placeholders(
    item: &mut Item,
    in_env: bool,
    spec: &CargoConfigSpec,
    base: &Path,
) -> Result<(), String> {
    match item {
        Item::Table(t) => {
            for (_, i) in t.iter_mut() {
                resolve_placeholders(i, in_env, spec, base)?;
            }
        }
        Item::Value(v) => resolve_value(v, in_env, spec, base)?,
        Item::ArrayOfTables(a) => {
            for t in a.iter_mut() {
                for (_, i) in t.iter_mut() {
                    resolve_placeholders(i, in_env, spec, base)?;
                }
            }
        }
        Item::None => {}
    }
    Ok(())
}

/// Does the `[env]` row `key` (as the descriptor authored it) say `force = true`?
fn is_forced(env: &Table, key: &str) -> bool {
    env.get(key)
        .and_then(Item::as_inline_table)
        .and_then(|t| t.get("force"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn resolve_value(
    v: &mut Value,
    in_env: bool,
    spec: &CargoConfigSpec,
    base: &Path,
) -> Result<(), String> {
    match v {
        Value::String(s) if s.value().contains("${workspace}") => {
            let path = expand(s.value(), &spec.nano_ros_root);
            if in_env {
                let mut t = InlineTable::new();
                t.insert("value", relative_or_err(base, &path)?.into());
                t.insert("relative", true.into());
                *v = Value::InlineTable(t);
            } else {
                *v = path.display().to_string().into();
            }
        }
        Value::Array(a) => {
            for e in a.iter_mut() {
                resolve_value(e, false, spec, base)?;
            }
        }
        Value::InlineTable(t) => {
            // An `[env]` row that is already a table carries `force` beside its
            // `value`; the placeholder is in `value`, and `relative` joins it.
            let is_env_row = in_env && t.contains_key("value");
            let mut made_relative = false;
            for (k, inner) in t.iter_mut() {
                if let Value::String(s) = inner
                    && s.value().contains("${workspace}")
                {
                    let path = expand(s.value(), &spec.nano_ros_root);
                    if is_env_row && k == "value" {
                        *inner = relative_or_err(base, &path)?.into();
                        made_relative = true;
                    } else {
                        *inner = path.display().to_string().into();
                    }
                } else {
                    resolve_value(inner, false, spec, base)?;
                }
            }
            if made_relative {
                t.insert("relative", true.into());
                t.fmt();
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // GitHub #6748: a board's own arch C-flag row joins the forced row.
    #[test]
    fn a_boards_own_cflags_row_is_merged_between_profile_and_caller() {
        let board = descriptor_env_rows(Some(
            "[env]\nCFLAGS_armv7r_none_eabihf = \"--target=arm-ti-none-eabihf\"\n\
             CXXFLAGS_armv7r_none_eabihf = { value = \"-fx\", force = true }\nOTHER = 1\n",
        ));
        assert_eq!(
            board.get("CXXFLAGS_armv7r_none_eabihf").map(String::as_str),
            Some("-fx")
        );
        assert!(
            !board.contains_key("OTHER"),
            "a non-string row is not a flag row"
        );
        let none = |_: &str| None;
        let k = "CFLAGS_armv7r_none_eabihf";
        assert_eq!(
            board_then_caller(k, "armv7r-none-eabihf", &board, &none).as_deref(),
            Some("--target=arm-ti-none-eabihf")
        );
        // The caller's value, found through cc-rs's chain, comes after.
        let caller = |v: &str| (v == "TARGET_CFLAGS").then(|| "-O1".to_string());
        assert_eq!(
            board_then_caller(k, "armv7r-none-eabihf", &board, &caller).as_deref(),
            Some("--target=arm-ti-none-eabihf -O1")
        );
        // A key the board does not state is the caller's alone.
        let shell = |v: &str| (v == "CFLAGS_x").then(|| "-y".to_string());
        assert_eq!(
            board_then_caller("CFLAGS_x", "x", &board, &shell).as_deref(),
            Some("-y")
        );
        assert_eq!(board_then_caller("CFLAGS_z", "z", &board, &none), None);
    }

    use super::*;

    const ESP32: &str = r#"
[build]
target = "riscv32imc-unknown-none-elf"
[target.riscv32imc-unknown-none-elf]
rustflags = ["-C", "link-arg=-Tlinkall.x"]
[env]
ESP_LOG = "info"
[unstable]
build-std = ["core", "alloc"]
"#;

    fn spec() -> CargoConfigSpec {
        CargoConfigSpec {
            image_id: "esp32".into(),
            board: "esp32-qemu".into(),
            cargo_config: Some(ESP32.into()),
            target: Some("riscv32imc-unknown-none-elf".into()),
            nano_ros_root: PathBuf::from("/nros"),
            workspace: PathBuf::from("/nros/examples/workspaces/rust"),
            target_dir: PathBuf::from(
                "/nros/examples/workspaces/rust/build/esp32-zenoh/esp32_entry/target",
            ),
            env: BTreeMap::from([("NROS_EXECUTOR_MAX_NODES".into(), "2".into())]),
            path_env: BTreeMap::new(),
            patches: BTreeMap::new(),
            runner: None,
            build_hint: None,
            forced_env: BTreeMap::new(),
            opt_level: None,
        }
    }

    /// #6044 -- `${env:NAME}` reaches an SDK the user installed: the value is
    /// written where the token was, escaped for the TOML string it sits in.
    #[test]
    fn an_env_token_is_replaced_by_the_variable() {
        let text = "[env]\nFREERTOS_DIR = \"${env:TI_PSDK_RTOS_ROOT}/freertos\"\n";
        let got = expand_env_tokens(text, "j784s4", |n| {
            (n == "TI_PSDK_RTOS_ROOT").then(|| r#"/opt/ti/psdk "rtos""#.to_string())
        })
        .unwrap();
        let v: toml::Value = toml::from_str(&got).unwrap();
        assert_eq!(
            v["env"]["FREERTOS_DIR"].as_str(),
            Some(r#"/opt/ti/psdk "rtos"/freertos"#)
        );
        // No token, no change.
        assert_eq!(expand_env_tokens(ESP32, "b", |_| None).unwrap(), ESP32);
    }

    /// #6044 -- an unset (or empty) variable is refused with its name, never
    /// written as an empty path.
    #[test]
    fn an_unset_env_token_is_refused_naming_the_variable() {
        let text = "[env]\nFREERTOS_DIR = \"${env:TI_PSDK_RTOS_ROOT}/freertos\"\n";
        for lookup in [None, Some(String::new())] {
            let err = expand_env_tokens(text, "j784s4", |_| lookup.clone()).unwrap_err();
            assert!(
                err.contains("`TI_PSDK_RTOS_ROOT` is not set") && err.contains("`j784s4`"),
                "{err}"
            );
        }
        let err = expand_env_tokens("A = \"${env:1BAD}\"", "b", |_| Some("x".into())).unwrap_err();
        assert!(err.contains("not an environment variable name"), "{err}");
        let err = expand_env_tokens("A = \"${env:OPEN", "b", |_| Some("x".into())).unwrap_err();
        assert!(err.contains("no closing"), "{err}");
    }

    /// #6044 -- `render` expands the token in the descriptor's text.
    #[test]
    fn render_expands_an_env_token_in_the_descriptor() {
        // A variable every test process has.
        let path = std::env::var("PATH").expect("PATH is set");
        let mut s = spec();
        s.cargo_config = Some(ESP32.replace(
            "ESP_LOG = \"info\"\n",
            "ESP_LOG = \"info\"\nSDK_PATHS = \"${env:PATH}\"\n",
        ));
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(v["env"]["SDK_PATHS"].as_str(), Some(path.as_str()));
    }

    #[test]
    fn a_path_env_row_is_relative_to_the_grandparent_and_marked_relative() {
        let mut s = spec();
        s.path_env.insert(
            "NROS_BOARD_TOML".into(),
            PathBuf::from("/nros/packages/boards/nros-board-esp32-qemu/nros-board.toml"),
        );
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(
            v["env"]["NROS_BOARD_TOML"]["value"].as_str(),
            Some("../../../../../packages/boards/nros-board-esp32-qemu/nros-board.toml")
        );
        assert_eq!(
            v["env"]["NROS_BOARD_TOML"]["relative"].as_bool(),
            Some(true)
        );
    }

    /// cargo refuses `--profile nros-minsizerel` unless a DISCOVERED config or
    /// the manifest defines it; carrying the presets here is what lets the
    /// working directory stop mattering (phase-445 W4b).
    #[test]
    fn the_nros_profiles_are_carried_from_the_one_table() {
        let v = parsed(&render(&spec(), &cfg_path()).unwrap());
        for preset in nros_cargo_profile::PRESETS {
            let block = &v["profile"][preset.name];
            for setting in preset.settings {
                let found = match setting.key.split_once('.') {
                    Some((head, leaf)) => block.get(head).and_then(|t| t.get(leaf)),
                    None => block.get(setting.key),
                };
                assert!(
                    found.is_some(),
                    "[profile.{}] lacks {}",
                    preset.name,
                    setting.key
                );
            }
        }
        assert_eq!(
            v["profile"]["nros-minsizerel"]["opt-level"].as_str(),
            Some("s")
        );
    }

    /// The cargo road carries an image's declared `opt_level` over every
    /// preset (and `dev`/`release`); without one each preset keeps its own
    /// level and no `dev`/`release` table is written.
    #[test]
    fn a_declared_opt_level_overrides_every_profile_on_the_cargo_road() {
        let mut s = spec();
        s.opt_level = Some(nros_cargo_profile::OptLevel::Z);
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        for name in nros_cargo_profile::overridable_profiles() {
            assert_eq!(
                v["profile"][name]["opt-level"].as_str(),
                Some("z"),
                "[profile.{name}]"
            );
        }
        assert_eq!(
            v["profile"]["nros-minsizerel"]["lto"].as_str(),
            Some("fat"),
            "the rest of the preset stays"
        );
        s.opt_level = Some(nros_cargo_profile::OptLevel::O1);
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(
            v["profile"]["nros-minsizerel"]["opt-level"].as_integer(),
            Some(1)
        );

        let v = parsed(&render(&spec(), &cfg_path()).unwrap());
        for preset in nros_cargo_profile::PRESETS {
            let want = preset
                .settings
                .iter()
                .find(|s| s.key == "opt-level")
                .map(nros_cargo_profile::toml_value)
                .expect("every preset states opt-level");
            assert_eq!(
                v["profile"][preset.name]["opt-level"].to_string(),
                want,
                "[profile.{}]",
                preset.name
            );
        }
        assert!(v["profile"].get("dev").is_none());
        assert!(v["profile"].get("release").is_none());
    }

    /// Issue 2692, the cargo road: the arch C-flag rows are written `force`d,
    /// so a variable the shell exports cannot silently replace the profile
    /// (the row already carries the user's value, merged).
    #[test]
    fn the_arch_cflags_rows_are_forced() {
        let mut s = spec();
        s.forced_env.insert(
            "CFLAGS_armv7r_none_eabihf".into(),
            "-mcpu=cortex-r5 -mfpu=vfpv3-d16 -mfloat-abi=hard".into(),
        );
        let text = render(&s, &cfg_path()).unwrap();
        let doc: toml::Table = toml::from_str(&text).unwrap();
        let row = &doc["env"]["CFLAGS_armv7r_none_eabihf"];
        assert_eq!(row["force"].as_bool(), Some(true), "{text}");
        assert_eq!(
            row["value"].as_str(),
            Some("-mcpu=cortex-r5 -mfpu=vfpv3-d16 -mfloat-abi=hard"),
            "{text}"
        );
    }

    #[test]
    fn a_build_hint_replaces_the_default_command_in_the_header() {
        let mut s = spec();
        s.build_hint = Some("cargo build --manifest-path talker/Cargo.toml".into());
        let body = render(&s, &cfg_path()).unwrap();
        assert!(
            body.contains("#   cargo build --manifest-path talker/Cargo.toml\n"),
            "{body}"
        );
        assert!(!body.contains("<this dir>"), "{body}");
    }

    fn cfg_path() -> PathBuf {
        PathBuf::from("/nros/examples/workspaces/rust/build/esp32-zenoh/esp32_entry")
            .join(FILE_NAME)
    }

    fn parsed(body: &str) -> toml::Value {
        toml::from_str(body).expect("the generated file is TOML")
    }

    #[test]
    fn relative_paths_are_relative_to_the_grandparent() {
        // Measured: cargo resolves a `--config` file's relative paths against
        // the parent of the file's directory. The target dir is INSIDE the
        // image's entry dir, so from `build/<coord>/` it is `<entry>/target`.
        let v = parsed(&render(&spec(), &cfg_path()).unwrap());
        assert_eq!(
            v["build"]["target-dir"].as_str(),
            Some("esp32_entry/target")
        );
        assert_eq!(
            v["env"]["NROS_WORKSPACE_ROOT"]["value"].as_str(),
            Some("../..")
        );
        assert_eq!(
            v["env"]["NROS_WORKSPACE_ROOT"]["relative"].as_bool(),
            Some(true)
        );
    }

    /// #6202 — every entry names the nano-ros tree, so a board crate
    /// outside it (a user's board package) finds it from its build script.
    #[test]
    fn the_nano_ros_tree_is_named_for_out_of_tree_crates() {
        let v = parsed(&render(&spec(), &cfg_path()).unwrap());
        let row = &v["env"]["NROS_SOURCE_DIR"];
        assert_eq!(row["relative"].as_bool(), Some(true));
        assert_eq!(row["force"].as_bool(), Some(true));
        let base = cfg_path().parent().unwrap().parent().unwrap().to_path_buf();
        assert_eq!(
            crate::builder::paths::lexical_normalize(&base.join(row["value"].as_str().unwrap())),
            spec().nano_ros_root
        );
    }

    // RFC-0144 D2.
    #[test]
    fn a_zig_link_placeholder_names_the_generated_driver_beside_the_file() {
        let mut s = spec();
        s.cargo_config =
            Some("[target.riscv32imc-unknown-none-elf]\nlinker = \"${zig_link}\"\n".into());
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(
            v["target"]["riscv32imc-unknown-none-elf"]["linker"].as_str(),
            Some("esp32_entry/nros-zig-link")
        );
    }

    #[test]
    fn writing_a_zig_link_setting_writes_an_executable_driver() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("build").join("img_entry").join(FILE_NAME);
        let mut s = spec();
        s.target_dir = cfg.parent().unwrap().join("target");
        s.cargo_config =
            Some("[target.riscv32imc-unknown-none-elf]\nlinker = \"${zig_link}\"\n".into());
        s.nano_ros_root = dir.path().to_path_buf();
        s.workspace = dir.path().to_path_buf();
        s.patches.clear();
        s.path_env.clear();
        write(&s, &cfg).unwrap();
        let driver = cfg.parent().unwrap().join(ZIG_LINK_FILE);
        let text = std::fs::read_to_string(&driver).unwrap();
        assert!(
            text.starts_with("#!/bin/sh\n") && text.contains("exec zig-cc"),
            "{text}"
        );
        let mode = std::fs::metadata(&driver).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "{mode:o}");
        // A board without the placeholder gets no driver.
        let plain = dir.path().join("build").join("other_entry").join(FILE_NAME);
        let mut s2 = s.clone();
        s2.cargo_config = None;
        s2.target_dir = plain.parent().unwrap().join("target");
        write(&s2, &plain).unwrap();
        assert!(!plain.parent().unwrap().join(ZIG_LINK_FILE).exists());
    }

    #[test]
    fn the_board_template_is_carried_verbatim() {
        let v = parsed(&render(&spec(), &cfg_path()).unwrap());
        assert_eq!(
            v["build"]["target"].as_str(),
            Some("riscv32imc-unknown-none-elf")
        );
        assert_eq!(v["env"]["ESP_LOG"].as_str(), Some("info"));
        assert!(v["unstable"]["build-std"].is_array());
        assert!(v["target"]["riscv32imc-unknown-none-elf"]["rustflags"].is_array());
    }

    /// RFC-0145 D5 — a compact-log image links with `--build-id`, a text one
    /// does not, so a text image's loadable bytes are what they were.
    #[test]
    fn only_a_compact_log_image_links_a_build_id() {
        let flags = |format: Option<&str>| {
            let mut s = spec();
            s.cargo_config = Some(
                "[target.thumbv7m-none-eabi]\nrustflags = [\"-C\", \"link-arg=-Tx.ld\"]\n".into(),
            );
            s.target = Some("thumbv7m-none-eabi".into());
            if let Some(f) = format {
                s.env.insert("NROS_LOG_FORMAT".into(), f.into());
            }
            let v = parsed(&render(&s, &cfg_path()).unwrap());
            v["target"]["thumbv7m-none-eabi"]["rustflags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(flags(None), ["-C", "link-arg=-Tx.ld"]);
        assert_eq!(flags(Some("text")), ["-C", "link-arg=-Tx.ld"]);
        assert_eq!(
            flags(Some("compact")),
            ["-C", "link-arg=-Tx.ld", "-C", COMPACT_LOG_LINK_ARG]
        );
    }

    #[test]
    fn an_inferred_triple_becomes_build_target() {
        // Issue 0951: the mps2 FreeRTOS descriptor states its triple only as a
        // `[target.<triple>]` header. `--target` used to carry it; this file
        // is now the one carrier.
        let mut s = spec();
        s.cargo_config = Some("[target.thumbv7m-none-eabi]\nrustflags = []\n".into());
        s.target = Some("thumbv7m-none-eabi".into());
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(v["build"]["target"].as_str(), Some("thumbv7m-none-eabi"));
    }

    #[test]
    fn a_target_spec_path_is_written_absolute_and_matches_its_stem() {
        // The nuttx-riscv board names its own spec; `${workspace}` outside
        // `[env]` has no config-relative mechanism, so it is written absolute,
        // and the pinned triple (the stem) must not read as a second triple.
        let mut s = spec();
        s.cargo_config = Some(
            "[build]\ntarget = \"${workspace}/packages/boards/b/riscv32imac-unknown-nuttx-elf.json\"\n\
             [target.riscv32imac-unknown-nuttx-elf]\nlinker = \"riscv-none-elf-gcc\"\n"
                .into(),
        );
        s.target = Some("riscv32imac-unknown-nuttx-elf".into());
        let v = parsed(&render(&s, &cfg_path()).expect("stem matches the pinned triple"));
        assert_eq!(
            v["build"]["target"].as_str(),
            Some("/nros/packages/boards/b/riscv32imac-unknown-nuttx-elf.json")
        );
        s.target = Some("thumbv7m-none-eabi".into());
        assert!(
            render(&s, &cfg_path()).is_err(),
            "a different stem still disagrees"
        );
    }

    /// phase-528 W2 — the board's `[board.run.qemu]` line becomes the cargo
    /// `runner` of its triple, beside the template's own rustflags.
    #[test]
    fn the_board_run_line_becomes_the_triples_cargo_runner() {
        let mut s = spec();
        s.cargo_config = Some("[target.thumbv7m-none-eabi]\nrustflags = []\n".into());
        s.target = Some("thumbv7m-none-eabi".into());
        s.runner = Some("qemu-system-arm -machine mps2-an385 -nographic -kernel".into());
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        let t = &v["target"]["thumbv7m-none-eabi"];
        assert_eq!(
            t["runner"].as_str(),
            Some("qemu-system-arm -machine mps2-an385 -nographic -kernel")
        );
        assert!(t["rustflags"].is_array());

        // No triple, no `[target.<triple>]` to carry it: refused, not dropped.
        s.cargo_config = None;
        s.target = None;
        assert!(render(&s, &cfg_path()).is_err());
    }

    #[test]
    fn two_triples_for_one_board_is_an_error() {
        let mut s = spec();
        s.target = Some("thumbv7m-none-eabi".into());
        let e = render(&s, &cfg_path()).expect_err("disagreement");
        assert!(e.contains("esp32-qemu"), "{e}");
    }

    #[test]
    fn a_hosted_board_gets_no_target_but_still_a_target_dir() {
        let mut s = spec();
        s.cargo_config = None;
        s.target = None;
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert!(v["build"].get("target").is_none());
        assert!(v["build"]["target-dir"].is_str());
    }

    #[test]
    fn derived_env_rows_are_env_and_never_forced() {
        // A lane that sets the same variable must win (RFC-0049's ladder).
        let body = render(&spec(), &cfg_path()).unwrap();
        let v = parsed(&body);
        assert_eq!(v["env"]["NROS_EXECUTOR_MAX_NODES"].as_str(), Some("2"));
        // The one forced row is the nano-ros tree (#6202), which `nros build`
        // knows better than any inherited value; no derived row is forced.
        let forced: Vec<&str> = body
            .lines()
            .filter(|l| l.contains("force = true"))
            .collect();
        assert!(
            forced.iter().all(|l| l.starts_with("NROS_SOURCE_DIR ")),
            "{body}"
        );
    }

    #[test]
    fn descriptor_patch_rows_merge_with_the_callers_relative_to_the_base() {
        let mut s = spec();
        s.cargo_config = Some(
            "[patch.crates-io]\nvendored = { path = \"${workspace}/third-party/vendor/vendored\" }\n".into(),
        );
        s.target = None;
        s.patches.insert(
            "nros-core".into(),
            PathBuf::from("/nros/packages/core/nros-core"),
        );
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        let rows = &v["patch"]["crates-io"];
        assert_eq!(
            rows["vendored"]["path"].as_str(),
            Some("../../../../../third-party/vendor/vendored")
        );
        assert_eq!(
            rows["nros-core"]["path"].as_str(),
            Some("../../../../../packages/core/nros-core")
        );
    }

    #[test]
    fn a_workspace_placeholder_in_env_becomes_a_relative_env_row() {
        let mut s = spec();
        s.cargo_config = Some(
            "[env]\nCFG = { value = \"${workspace}/packages/boards/b/config\", force = true }\n"
                .into(),
        );
        s.target = None;
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(
            v["env"]["CFG"]["value"].as_str(),
            Some("../../../../../packages/boards/b/config")
        );
        assert_eq!(v["env"]["CFG"]["relative"].as_bool(), Some(true));
        assert_eq!(
            v["env"]["CFG"]["force"].as_bool(),
            Some(true),
            "authored force survives"
        );
    }

    /// Issue 1820 — the cargo-leaf road restates the board facts as caller
    /// rows; the descriptor's `force` must survive both kinds of rewrite.
    #[test]
    fn a_caller_row_restating_a_forced_descriptor_row_keeps_force() {
        let mut s = spec();
        s.cargo_config = Some(
            "[env]\nCFG = { value = \"${workspace}/packages/boards/b/config\", force = true }\n\
             PORT = { value = \"risc-v64/gnu\", force = true }\nLOOSE = \"x\"\n"
                .into(),
        );
        s.target = None;
        s.path_env.insert(
            "CFG".into(),
            PathBuf::from("/nros/packages/boards/b/config"),
        );
        s.env.insert("PORT".into(), "risc-v64/gnu".into());
        s.env.insert("LOOSE".into(), "y".into());
        let v = parsed(&render(&s, &cfg_path()).unwrap());
        assert_eq!(v["env"]["CFG"]["force"].as_bool(), Some(true), "path row");
        assert_eq!(v["env"]["CFG"]["relative"].as_bool(), Some(true));
        assert_eq!(v["env"]["PORT"]["force"].as_bool(), Some(true), "plain row");
        assert_eq!(v["env"]["PORT"]["value"].as_str(), Some("risc-v64/gnu"));
        // Not forced by the descriptor: the caller's value, still never forced.
        assert_eq!(v["env"]["LOOSE"].as_str(), Some("y"));
    }

    #[test]
    fn no_absolute_path_is_written_for_an_in_tree_image() {
        let body = render(&spec(), &cfg_path()).unwrap();
        assert!(!body.contains("\"/nros"), "{body}");
    }

    #[test]
    fn writing_twice_does_not_touch_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = spec();
        s.nano_ros_root = tmp.path().to_path_buf();
        s.workspace = tmp.path().join("ws");
        s.target_dir = tmp.path().join("ws/build/c/e/target");
        let p = tmp.path().join("ws/build/c/e").join(FILE_NAME);
        write(&s, &p).unwrap();
        let m1 = std::fs::metadata(&p).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&s, &p).unwrap();
        assert_eq!(m1, std::fs::metadata(&p).unwrap().modified().unwrap());
    }
}
