//! Where a consumer looks for the SystemModel.
//!
//! The model is becoming a BUILD ARTIFACT. Until W4 deletes the committed
//! copies, both locations exist, so every consumer needs the same search order
//! — and there are three consumers that each derived the path independently:
//!
//!   * `nros-macros` — `pkg_index.resolve_pkg(bringup).join("config/system_model.yaml")`
//!   * `nros-build`  — `bringup_dir.join("config/system_model.yaml")`
//!   * `cmake/NanoRosEntry.cmake` — a `MODEL <path>` argument with the same default
//!
//! Three copies of a path policy is how the two `SchedTaskRtosSpec` mirrors drifted
//! earlier in this phase, so the policy lives here once and the consumers call
//! it.
//!
//! # The order, and why
//!
//! 1. `$NROS_MODEL_DIR` — a SHARED build root. The `nros build` builder sets this
//!    when several entry crates use one bringup and should share a single
//!    regeneration. Highest priority because it is an explicit instruction.
//! 2. `$OUT_DIR/nros/` — the per-crate cargo build output. This is the W3.a
//!    decision's default for the cargo path: it exists for a standalone
//!    copy-out example exactly as it does inside a workspace, which is what
//!    lets W3.c need no special case.
//! 3. `<bringup>/<model_rel>` — the committed source copy. The legacy location,
//!    still authoritative until W4.
//!
//! The fallback is what makes this landable on its own: with nothing
//! generating into (1) or (2), every consumer resolves exactly as before.

use std::path::{Path, PathBuf};

/// `p` with its `.` and `..` components folded away, without touching the
/// filesystem: `<ws>/src/zephyr_entry/../demo_bringup` is `<ws>/src/demo_bringup`.
///
/// Every rule here derives a place from a bringup's PARENTS
/// (`<ws>/src/<bringup>`, so `<ws>` is two levels up), and a parent is
/// lexical: the grandparent of the unfolded spelling above is
/// `<ws>/src/zephyr_entry`. Each public function here folds its `bringup_dir`
/// first, so no caller has to. A `..` that would climb above a relative
/// path's start is kept.
// Issue 2767 -- a hand-written entry names its bringup relative to itself;
// unfolded, the generated launch tree was looked for under the entry, the
// model's recorded launch input read as missing, and the census check
// refused a model that was current.
#[must_use]
pub fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Candidate model paths for `bringup_dir`/`model_rel`, most-preferred first.
///
/// `model_rel` is the bringup-relative path (`config/system_model.yaml`, or a
/// variant like `config/talker_model.yaml`). Build-output candidates use only
/// its FILE NAME: a build directory is already scoped to one build, so
/// re-nesting `config/` there would add a level that means nothing.
pub fn model_search_paths(bringup_dir: &Path, model_rel: &str) -> Vec<PathBuf> {
    let bringup_dir = &lexical(bringup_dir);
    let name = Path::new(model_rel)
        .file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("system_model.yaml"));
    // The bringup's own directory name namespaces the build-output copies. A
    // flat layout collides whenever a workspace has two bringups (both emit
    // `system_model.yaml`), and the loser vanishes silently.
    let bringup = bringup_dir.file_name().map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("NROS_MODEL_DIR") {
        let dir = Path::new(&dir);
        if let Some(b) = &bringup {
            out.push(dir.join(b).join(&name));
        }
        out.push(dir.join(&name));
    }
    if let Some(dir) = std::env::var_os("OUT_DIR") {
        let dir = Path::new(&dir).join("nros");
        // Keyed on the bringup's PATH, not its name — issue 0825. `$OUT_DIR`
        // is per-crate for a build script but SHARED by every test binary of
        // a package, and `demo_bringup` is the name nearly every fixture uses,
        // so a bare name makes one test's model shadow another's. Same hash
        // the cache fallback already uses, for the same reason.
        out.push(dir.join(build_scoped_dir(bringup_dir)).join(&name));
        out.push(dir.join(&name));
    }
    // phase-330 W4/W7 — the WORKSPACE build root, where `nros sync` writes by
    // default once the committed copies are gone: `<ws>/build/nros/models/
    // <bringup>/<name>`. Derived from the conventional `<ws>/src/<bringup>`
    // layout (bringup_dir/../../build) so NO env wiring is needed for the
    // in-tree flows (west entry crates have neither OUT_DIR nor
    // NROS_MODEL_DIR at macro expansion). A bringup outside that layout
    // simply contributes no candidate here.
    //
    // Issue 2862 -- `<ws>` is [`workspace_root`], not the grandparent: a
    // bringup nested below `src/` (`<ws>/src/test_bringup/<b>`) is legal.
    if let (Some(b), Ok(ws_root)) = (&bringup, workspace_root(bringup_dir)) {
        out.push(
            ws_root
                .join("build")
                .join("nros")
                .join("models")
                .join(b)
                .join(&name),
        );
    }
    // Standalone copy-out / single-pkg self-bringups (W3.c): the bringup dir
    // IS the workspace root (`nros sync` run inside it writes
    // `<bringup>/build/nros/models/<bringup>/…`), so the ws-layout rung above
    // misses by two levels. Same namespacing, rooted at the bringup itself.
    if let Some(b) = &bringup {
        out.push(
            bringup_dir
                .join("build")
                .join("nros")
                .join("models")
                .join(b)
                .join(&name),
        );
    }
    out.push(bringup_dir.join(model_rel));
    out
}

/// The root `nros sync` generates a launchless
/// bringup's launch tree under: `<ws>/build/nros/launch/<bringup>/`, beside
/// the models' own build root (`<ws>` is `bringup_dir/../..`, the
/// conventional `<ws>/src/<bringup>` layout [`model_search_paths`] already
/// derives).
///
/// The root MIRRORS the bringup's own layout: the launch file is at
/// `<root>/launch/system.launch.xml` and a copy of `system.toml` at
/// `<root>/system.toml`, and the resolver is handed `<root>` as the bringup
/// root. So a generated launch file and the same file authored at
/// `<bringup>/launch/` resolve the SAME model, byte for byte (`meta.inputs`
/// records `launch/system.launch.xml` and `system.toml` either way), and the
/// model stays portable. A recorded input is read back through
/// [`recorded_input_path`], which reads `system.toml` from the bringup itself,
/// so the copy can never stand in for an edited original.
///
/// `None` for a single-package leaf (its own root, see
/// [`generated_launch_dir`]) and for a bringup outside that layout.
#[must_use]
pub fn generated_launch_root(bringup_dir: &Path) -> Option<PathBuf> {
    let bringup_dir = &lexical(bringup_dir);
    if crate::leaf_system::is_package_dir(bringup_dir) {
        return None;
    }
    let name = bringup_dir.file_name()?;
    let ws_root = workspace_root(bringup_dir).ok()?;
    Some(ws_root.join("build").join("nros").join("launch").join(name))
}

/// The marker file that says "this directory is a workspace root"
/// (`nros new` writes it; `nros_pkg_index::detect_workspace_root` reads it).
pub const WORKSPACE_MARKER: &str = ".colcon_workspace";

// Issue 2862; a marked bringup outside `src/`: GitHub #7652.
/// The workspace a (non-leaf) bringup belongs to. The one
/// answer every rule that places a bringup's build output asks
/// ([`generated_launch_root`], the build-output rung of
/// [`model_search_paths`]), and the image facts answer from a bringup
/// (`nros dev image facts`, which the Zephyr module hook asks).
///
/// 1. The nearest ancestor holding [`WORKSPACE_MARKER`] whose `src/` holds
///    the bringup (at any depth): the structural statement.
/// 2. Else the nearest ancestor that is either the parent of a `src/` holding
///    the bringup and not itself a package (no `package.xml`), as colcon finds
///    packages at any depth under `<ws>/src/` (`<ws>/src/<bringup>` and
///    `<ws>/src/test_bringup/<bringup>` both answer `<ws>`, and a `src/`
///    inside a package is passed over), or holds [`WORKSPACE_MARKER`] with the
///    bringup anywhere below it. The second is a bringup outside `src/`
///    (`<ws>/images/<bringup>`): package discovery searches the whole marked
///    workspace, so the bringup is found there, and its build output belongs
///    under that workspace too. Nearest first, so a nearer
///    `src/` still wins over a marker further up, and a marker wins over a
///    `src/` further up, such as a `~/src` the workspace was cloned into.
///
/// A single-package leaf is its own root and never asks (see
/// [`generated_launch_dir`]).
///
/// Neither rule looks above the nano-ros checkout that holds the bringup:
/// a checkout cloned under some `src/` is not inside a workspace.
///
/// # Errors
///
/// Neither rule applies: the bringup is in no workspace this can name, and the
/// reason says how to put it in one. There is no fallback to the grandparent:
/// that silently put a nested bringup's build output under `<ws>/src/build/`.
pub fn workspace_root(bringup_dir: &Path) -> Result<PathBuf, String> {
    let bringup_dir = lexical(bringup_dir);
    // GitHub #6616 — never above the nano-ros checkout that holds the bringup.
    // A workspace inside the checkout (an in-tree example) never contains the
    // checkout, so an answer above it is a directory that merely happens to
    // be named `src` above the clone: `<home>/src/nano-ros` answered
    // `<home>`, and the package walk scanned `$HOME` and the SDK store.
    let checkout = nros_build_paths::checkout_root_of(&bringup_dir);
    let inside = |a: &Path| checkout.as_deref().is_none_or(|c| a.starts_with(c));
    let ancestors = || bringup_dir.ancestors().skip(1).take_while(|a| inside(a));
    if let Some(ws) = ancestors()
        .find(|a| a.join(WORKSPACE_MARKER).is_file() && bringup_dir.starts_with(a.join("src")))
    {
        return Ok(ws.to_path_buf());
    }
    let parent_of_src = |a: &Path| {
        let src = a.join("src");
        src != bringup_dir && bringup_dir.starts_with(&src) && !a.join("package.xml").is_file()
    };
    if let Some(ws) = ancestors().find(|a| a.join(WORKSPACE_MARKER).is_file() || parent_of_src(a)) {
        return Ok(ws.to_path_buf());
    }
    Err(format!(
        "the bringup {} is in no workspace: no ancestor holds `{WORKSPACE_MARKER}`, and no \
         ancestor `src/` sits outside a package. Add `{WORKSPACE_MARKER}` at the workspace \
         root (the bringup may then sit anywhere below it), or put the bringup under \
         `<workspace>/src/` (at any depth)",
        bringup_dir.display()
    ))
}

/// Where the generated launch file of `bringup_dir` lives:
/// `<generated_launch_root>/launch/` for a bringup. A single-package leaf (a
/// `system.toml` beside code, being retired) is its own workspace
/// root, so its file is under `<leaf>/build/nros/launch/<leaf>/`, where its
/// sync has always written it.
#[must_use]
pub fn generated_launch_dir(bringup_dir: &Path) -> Option<PathBuf> {
    let bringup_dir = &lexical(bringup_dir);
    if crate::leaf_system::is_package_dir(bringup_dir) {
        let name = bringup_dir.file_name()?;
        return Some(
            bringup_dir
                .join("build")
                .join("nros")
                .join("launch")
                .join(name),
        );
    }
    generated_launch_root(bringup_dir).map(|r| r.join("launch"))
}

/// The directory a bringup's launch files are
/// read from: its authored `launch/` when it has one, else the generated one
/// ([`generated_launch_dir`]). The ONE answer every reader of "the bringup's
/// launch file" asks, so an authored and a generated launch file are seen
/// identically, and adding `launch/` replaces the generated file.
#[must_use]
pub fn launch_dir(bringup_dir: &Path) -> PathBuf {
    let bringup_dir = &lexical(bringup_dir);
    let authored = bringup_dir.join("launch");
    if authored.is_dir() {
        return authored;
    }
    generated_launch_dir(bringup_dir).unwrap_or(authored)
}

/// The root a bringup's model records its inputs relative to, and the
/// `--bringup-root` its resolve is given: the bringup itself, or its
/// [`generated_launch_root`] when its launch file is generated.
#[must_use]
pub fn launch_root(bringup_dir: &Path) -> PathBuf {
    let bringup_dir = &lexical(bringup_dir);
    if bringup_dir.join("launch").is_dir() {
        return bringup_dir.to_path_buf();
    }
    generated_launch_root(bringup_dir).unwrap_or_else(|| bringup_dir.to_path_buf())
}

/// The `system.toml` a bringup's resolve is handed: its own, or the copy in
/// its [`generated_launch_root`] (which the resolver records as
/// `system.toml`, as it records the bringup's own).
#[must_use]
pub fn resolve_system_toml(bringup_dir: &Path) -> PathBuf {
    let bringup_dir = &lexical(bringup_dir);
    launch_root(bringup_dir).join("system.toml")
}

/// The file a model's recorded input `rel` names, for `bringup_dir`:
/// `system.toml` is always the bringup's own, every other input is under
/// [`launch_root`]. An absolute `rel` is returned as is.
#[must_use]
pub fn recorded_input_path(bringup_dir: &Path, rel: &Path) -> PathBuf {
    let bringup_dir = &lexical(bringup_dir);
    if rel == Path::new("system.toml") {
        return bringup_dir.join("system.toml");
    }
    launch_root(bringup_dir).join(rel)
}

/// Whether [`launch_dir`] answers with a generated directory for `bringup_dir`.
#[must_use]
pub fn launch_is_generated(bringup_dir: &Path) -> bool {
    let bringup_dir = &lexical(bringup_dir);
    !bringup_dir.join("launch").is_dir() && generated_launch_dir(bringup_dir).is_some()
}

/// The model path a consumer should read.
///
/// Returns the first candidate that exists. When none does, returns the LAST
/// candidate — the legacy committed location — purely so the error names a
/// stable path.
///
/// That is a naming convenience, NOT advice. The model
/// is a build artifact and `check-no-tracked-models` rejects a committed one,
/// so a caller reporting "not found" must tell the user to GENERATE it
/// (`nros sync`), never to create the path this returns. The three CLI messages
/// that got that backwards are fixed; keep new ones consistent.
pub fn resolve_model_path(bringup_dir: &Path, model_rel: &str) -> PathBuf {
    let candidates = model_search_paths(bringup_dir, model_rel);
    for c in &candidates {
        if c.is_file() {
            return c.clone();
        }
    }
    candidates
        .last()
        .cloned()
        .unwrap_or_else(|| bringup_dir.join(model_rel))
}

/// Map the INPUT coordinates of a system to the model's
/// bringup-relative path.
///
/// The user-facing input is `(bringup, launch file, launch args)`; the model
/// is a build artifact nobody names. This is the ONE mapping from the former
/// to the latter, shared by `nros::main!(launch = …)`, `nros-build` and (via
/// the CLI) `nano_ros_entry(LAUNCH …)` — the same one-home rule as
/// [`model_search_paths`] above.
///
/// Rules (derive-plus-declare):
/// 1. `args` non-empty → a `[[model]]` declaration in `system.toml` matching
///    `(launch, args)` MUST exist (declarations are the SSoT for which
///    bindings exist); its `out` names the model.
/// 2. A declaration matching `(launch, no args)` also wins when present.
/// 3. No declaration: the DEFAULT launch (explicit `[system] default_launch`,
///    or the conventional `system.launch.xml`) maps to
///    `config/system_model.yaml`; any other launch maps to
///    `config/<stem>_model.yaml` (stem = file name minus `.launch.xml`).
///
/// Returns the bringup-relative path (`config/<name>`), which
/// [`resolve_model_path`] then locates (build dir first, committed fallback
/// until W4.a deletes it). Errors are strings naming what the USER must fix.
pub fn launch_to_model_rel(
    bringup_dir: &Path,
    launch_file: Option<&str>,
    args: &[(String, String)],
) -> Result<String, String> {
    let system_toml = bringup_dir.join("system.toml");
    // issue 1895 — the typed slice, the one parser of these two keys. A
    // `system.toml` that exists and does not parse is an error here; the raw
    // read it replaced answered "no declarations" and derived a default.
    let cfg = crate::system_launch::SystemLaunch::read(&system_toml)?;
    let default_launch = cfg.default_launch().to_string();
    let launch = launch_file.unwrap_or(&default_launch);

    // [[model]] declarations for this launch file.
    let decls: Vec<(Vec<(String, String)>, String)> = cfg
        .models
        .iter()
        .filter(|d| d.launch == launch)
        .map(|d| {
            let decl_args: Vec<(String, String)> =
                d.args.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            (decl_args, d.out.clone())
        })
        .collect();

    let mut want: Vec<(String, String)> = args.to_vec();
    want.sort();
    if let Some((_, out)) = decls.iter().find(|(a, _)| *a == want) {
        let out_rel = if out.contains('/') {
            out.clone()
        } else {
            format!("config/{out}")
        };
        return Ok(out_rel);
    }
    if !want.is_empty() {
        let known: Vec<String> = decls
            .iter()
            .map(|(a, out)| format!("{out} (args {a:?})"))
            .collect();
        return Err(format!(
            // phase-330 W4.0
            "no `[[model]]` declaration in `{}` matches launch `{launch}` with args {want:?} — \
             binding variants must be DECLARED. Declared for this launch: [{}]",
            system_toml.display(),
            known.join(", "),
        ));
    }

    // Derive rule.
    if launch == default_launch {
        return Ok("config/system_model.yaml".to_string());
    }
    let stem = launch
        .strip_suffix(".launch.xml")
        .or_else(|| launch.strip_suffix(".xml"))
        .unwrap_or(launch);
    let stem = stem.rsplit('/').next().unwrap_or(stem);
    Ok(format!("config/{stem}_model.yaml"))
}

/// The bringup's default launch file (`[system] default_launch`, or the
/// conventional `system.launch.xml`). An unparsable `system.toml` is an error
/// naming it, never the conventional name.
pub fn default_launch(bringup_dir: &Path) -> Result<String, String> {
    crate::system_launch::SystemLaunch::read(&bringup_dir.join("system.toml"))
        .map(|c| c.default_launch().to_string())
}

/// A launch file name and its argument bindings — the inputs that produce one
/// model.
pub type LaunchInputs = (String, Vec<(String, String)>);

/// The INVERSE of [`launch_to_model_rel`]: given a model's bringup-relative
/// path, the `(launch file, args)` that produce it.
///
/// A consumer addressed by model path (`nros::main!(model = "…")`) still has to
/// be able to RESOLVE that model from inputs when the artifact is absent, and
/// to do that it needs the inputs back. Declarations are checked first — they
/// are the SSoT for arg-bound variants — then the derive rule is reversed.
///
/// `Ok(None)` means the path does not correspond to any launch this bringup
/// has, which is a user error worth reporting with the model name in it. `Err`
/// is a `system.toml` that does not parse.
pub fn model_rel_to_inputs(
    bringup_dir: &Path,
    model_rel: &str,
) -> Result<Option<LaunchInputs>, String> {
    let cfg = crate::system_launch::SystemLaunch::read(&bringup_dir.join("system.toml"))?;
    if let Some(found) = model_name_to_inputs(&cfg, model_rel) {
        return Ok(Some(found));
    }
    // A per-target model (`config/<stem>.<target>.yaml`) has the inputs of
    // the model it splits.
    Ok(target_split_of(&cfg, model_rel).and_then(|(base, _)| model_name_to_inputs(&cfg, &base)))
}

fn model_name_to_inputs(
    cfg: &crate::system_launch::SystemLaunch,
    model_rel: &str,
) -> Option<LaunchInputs> {
    let name = Path::new(model_rel)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(model_rel);

    // 1. A `[[model]]` declaration whose `out` is this file.
    for d in &cfg.models {
        let out_name = Path::new(&d.out)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&d.out);
        if out_name != name {
            continue;
        }
        let args: Vec<(String, String)> =
            d.args.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        return Some((d.launch.clone(), args));
    }

    // 2. Reverse the derive rule.
    if name == "system_model.yaml" {
        return Some((cfg.default_launch().to_string(), Vec::new()));
    }
    name.strip_suffix("_model.yaml")
        .map(|stem| (format!("{stem}.launch.xml"), Vec::new()))
}

/// The model of `base_rel` resolved for one scheduling target:
/// `config/<stem>.<target>.yaml` beside `config/<stem>.yaml`.
// Issue 2601, RFC-0063 amendment 2026-12-02 (issue 3084).
/// A model is a function of (launch, args) AND of the target it is resolved
/// for, because the resolver folds in `<launch stem>.system.<target>.yaml`.
/// When the images of one (launch, args) all run on one target,
/// `nros sync` resolves `base_rel` for it and nothing is suffixed. When they
/// span several, it resolves one model per target: `base_rel` for the host
/// (`posix`), and this path for every other target. The census of the
/// (launch, args) sits beside `base_rel` either way, because what a census
/// records does not depend on the target.
pub fn target_model_rel(base_rel: &str, target: &str) -> String {
    match base_rel.strip_suffix(".yaml") {
        Some(stem) => format!("{stem}.{target}.yaml"),
        None => format!("{base_rel}.{target}"),
    }
}

/// The model `rel` splits and the target it is split for, or `None` when `rel`
/// is a model of its own.
// GitHub #6808.
/// A `[[model]]` declaration decides, not the file name: a declared
/// `out = "system_model.vp.yaml"` is its own model even beside
/// `system_model.yaml`, and `system_model.vp.zephyr.yaml` splits it.
pub fn target_split_of(
    cfg: &crate::system_launch::SystemLaunch,
    rel: &str,
) -> Option<(String, String)> {
    if declares_model(cfg, rel) {
        return None;
    }
    match split_target_model_rel(rel) {
        (base, Some(target)) => Some((base, target)),
        _ => None,
    }
}

/// Whether a `[[model]]` row's `out` names the file `rel` names.
pub fn declares_model(cfg: &crate::system_launch::SystemLaunch, rel: &str) -> bool {
    let file = |p: &str| Path::new(p).file_name().map(std::ffi::OsStr::to_os_string);
    cfg.models.iter().any(|d| file(&d.out) == file(rel))
}

/// The inverse of [`target_model_rel`], read off the name alone: `(base,
/// Some(t))` for `config/<stem>.<t>.yaml`, `(rel, None)` otherwise. A name
/// does not say whether a declared model has it; ask [`target_split_of`].
fn split_target_model_rel(rel: &str) -> (String, Option<String>) {
    let Some(stem) = rel.strip_suffix(".yaml") else {
        return (rel.to_string(), None);
    };
    let (dir, file) = match stem.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, stem),
    };
    match file.rsplit_once('.') {
        Some((base, target))
            if !base.is_empty()
                && !target.is_empty()
                && target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            let base = match dir {
                Some(d) => format!("{d}/{base}.yaml"),
                None => format!("{base}.yaml"),
            };
            (base, Some(target.to_string()))
        }
        _ => (rel.to_string(), None),
    }
}

/// [`launch_to_model_rel`] for an image on scheduling target `target`: the
/// per-target model when `nros sync` split this (launch, args) by target, the
/// shared one otherwise.
///
/// "Split" is read off the resolved tree, because `nros sync` is the one place
/// that sees every image of the bringup and their boards: it writes
/// `config/<stem>.<t>.yaml` only when the (launch, args) serves several
/// targets, and deletes it when that stops being true. Before any sync, no
/// split model exists and this answers the shared model, as before.
pub fn launch_to_model_rel_for_target(
    bringup_dir: &Path,
    launch_file: Option<&str>,
    args: &[(String, String)],
    target: Option<&str>,
) -> Result<String, String> {
    let base = launch_to_model_rel(bringup_dir, launch_file, args)?;
    Ok(select_target_model(bringup_dir, &base, target))
}

/// `base_rel`'s per-target model for `target` when `nros sync` wrote one,
/// `base_rel` otherwise. The second half of
/// [`launch_to_model_rel_for_target`], for a caller that already holds the
/// shared model's path and learns the target later (`nros::main!` resolves
/// its board after its launch).
pub fn select_target_model(bringup_dir: &Path, base_rel: &str, target: Option<&str>) -> String {
    match target {
        Some(t) if !t.is_empty() && t != HOST_SCHED_TARGET => {
            let split = target_model_rel(base_rel, t);
            if model_search_paths(bringup_dir, &split)
                .iter()
                .any(|p| p.is_file())
            {
                split
            } else {
                base_rel.to_string()
            }
        }
        _ => base_rel.to_string(),
    }
}

/// The scheduling target a shared (unsplit) model is resolved for when its
/// images span several: the host's. Its model keeps the unsuffixed name.
pub const HOST_SCHED_TARGET: &str = "posix";

/// The `nros-launch-resolve` helper's file name — in a checkout, in the store's
/// `bin/`, and beside an installed `nros`.
pub const LAUNCH_RESOLVER: &str = "nros-launch-resolve";

/// The `nros-launch-resolve` helper, by ABSOLUTE path.
///
/// Never `$PATH`: a stale `~/.nros/bin` copy silently shadows the
/// in-tree one and resolves with an older schema. The order is explicit
/// override, then this checkout, then the installed store.
///
/// With no path to anchor "this checkout" to, this is
/// [`launch_resolver_bin_near`] with none; prefer that wherever a path is in
/// hand.
pub fn launch_resolver_bin() -> Option<PathBuf> {
    launch_resolver_bin_near(None)
}

/// [`launch_resolver_bin`], with "this checkout" anchored to the checkout that
/// owns `near`.
///
/// `$NROS_REPO_DIR` used to be read here (first as given, then through the
/// worktree re-root rule). A linked worktree inherits it from the shell that
/// spawned it, pointing at the PARENT, so a model self-resolved while compiling
/// inside a worktree was produced by the parent checkout's resolver — and a
/// resolver from a different layer-2 checkout writes a model that is MISSING
/// DATA rather than failing. The one-owner-per-fact rule (amended 2026-10-12)
/// removed the variable: "this checkout" is the one that owns `near`, by the
/// marker walk — else, with no `near` or one in no checkout, the SDK root this
/// crate itself was compiled from (the D6-M rule: every nros crate is compiled
/// from inside one). If that checkout has not built its resolver,
/// the lookup falls through to the store rather than borrowing another tree's —
/// silent cross-tree skew is the defect, and a missing resolver already has a
/// remedy message at the caller.
pub fn launch_resolver_bin_near(near: Option<&Path>) -> Option<PathBuf> {
    launch_resolver_from(&LaunchResolverLadder {
        near,
        ..LaunchResolverLadder::from_env()
    })
}

/// [`launch_resolver_bin_near`] for a caller that IS an installed binary —
/// the `nros` CLI. `exe` adds the installed-layout rung (the
/// helper shipped beside it) and anchors "this checkout" when `near` is
/// `None`. `nros sync` and `nros locate tool nros-launch-resolve` both ask
/// this, so the CLI, the shell (which reads `nros locate`) and a build script
/// (which calls [`launch_resolver_bin_near`]) share ONE ladder.
pub fn launch_resolver_bin_for_exe(exe: &Path, near: Option<&Path>) -> Option<PathBuf> {
    launch_resolver_from(&ladder_for_exe(exe, near))
}

// Issue 2711; the refusal it joins is issue 0409's pin check.
/// Why [`launch_resolver_bin_for_exe`] answered `found` when a lower rung
/// than this checkout's own build did: `Some(text)` naming the empty
/// checkout rung, the rung that answered, and the one command that fills it.
/// `None` when `found` IS this checkout's build, or there is no checkout. A
/// refusal of `found` for a different play_launch pin appends it, so a fresh
/// worktree that built only its CLI is told its own resolver is missing, not
/// that some other binary is out of date.
pub fn launch_resolver_fallthrough_note(
    exe: &Path,
    near: Option<&Path>,
    found: &Path,
) -> Option<String> {
    fallthrough_note(&launch_resolver_rungs(&ladder_for_exe(exe, near)), found)
}

fn fallthrough_note(rungs: &[(&'static str, Option<PathBuf>)], found: &Path) -> Option<String> {
    let own = rungs
        .iter()
        .find(|(name, _)| *name == "this checkout's build")
        .and_then(|(_, p)| p.clone())?;
    if own == found || own.is_file() {
        return None;
    }
    let answered = rungs
        .iter()
        .find(|(_, p)| p.as_deref() == Some(found))
        .map_or("a lower rung", |(name, _)| *name);
    Some(format!(
        "This checkout has no `{LAUNCH_RESOLVER}` of its own ({} does not exist), \
         so the lookup fell through to {} ({answered}), which another install or \
         checkout built. In this checkout, run:\n\n    ./scripts/bootstrap.sh      \
         (contributors: just setup-launch-resolve; `just setup-cli` builds the CLI only, \
         `just setup-worktree` builds both)",
        own.display(),
        found.display(),
    ))
}

/// [`launch_resolver_missing_help`] over the ladder
/// [`launch_resolver_bin_for_exe`] asked, so the refusal names the rungs that
/// lookup actually tried.
pub fn launch_resolver_missing_help_for_exe(exe: &Path, near: Option<&Path>) -> String {
    launch_resolver_missing_help(&ladder_for_exe(exe, near))
}

fn ladder_for_exe<'a>(exe: &'a Path, near: Option<&'a Path>) -> LaunchResolverLadder<'a> {
    LaunchResolverLadder {
        near: Some(near.unwrap_or(exe)),
        beside: exe.parent(),
        ..LaunchResolverLadder::from_env()
    }
}

/// The inputs of the ONE `nros-launch-resolve` ladder, stated rather than
/// read, so the ladder is testable without the process environment (GitHub
/// 1850 folded `nros-cli-core`'s `resolver_from` onto this).
#[derive(Debug, Clone, Default)]
pub struct LaunchResolverLadder<'a> {
    /// `$NROS_LAUNCH_RESOLVE` — the twin of `$NROS_CLI`. A path that is not a
    /// file falls through: a stale variable must not be harder to diagnose
    /// than a missing tool.
    pub explicit: Option<PathBuf>,
    /// A path whose owning checkout is "this checkout".
    pub near: Option<&'a Path>,
    /// The checkout this code was compiled from — used only when `near` is in
    /// none (or absent), never as a second chance after it.
    pub own_checkout: Option<PathBuf>,
    /// The directory of the running installed binary — the installed layout
    /// ships the helper beside `nros`.
    pub beside: Option<&'a Path>,
    /// The store root; its `bin/` is the last rung.
    pub store: Option<PathBuf>,
}

impl LaunchResolverLadder<'_> {
    /// The process's own inputs: the variable, the compiled-from checkout and
    /// the store. `near`/`beside` are the caller's.
    pub fn from_env() -> Self {
        Self {
            explicit: std::env::var_os("NROS_LAUNCH_RESOLVE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            near: None,
            own_checkout: nros_build_paths::checkout_root_of(Path::new(env!("CARGO_MANIFEST_DIR"))),
            beside: None,
            store: Some(nros_build_paths::store::root_unchecked()),
        }
    }
}

/// Where `just setup-launch-resolve` puts the helper inside checkout `root`:
/// it is its OWN cargo workspace, so it lands under
/// `packages/cli/nros-launch-resolve/target/release/`, not beside an in-tree
/// `nros` in `packages/cli/target/release/`. The ONE Rust spelling of that
/// build output; the `nros` twin is `nros_build_paths::nros_cli_in_checkout`.
pub fn launch_resolver_in_checkout(root: &Path) -> PathBuf {
    root.join("packages/cli")
        .join(LAUNCH_RESOLVER)
        .join("target/release")
        .join(LAUNCH_RESOLVER)
}

/// The ladder itself, pure in its inputs:
///
///   1. `explicit` (`$NROS_LAUNCH_RESOLVE`);
///   2. this checkout's build — the checkout owning `near`, else
///      `own_checkout` (a worktree never borrows its parent's);
///   3. beside the running binary — the installed layout;
///   4. `<store>/bin/`.
///
/// Never `$PATH`. The rung `scripts/build/launch-resolver-
/// identity.sh` used to add, `$CARGO_TARGET_DIR/release`, is deliberately NOT
/// one: an ambient target dir is a property of a shell, not of a checkout, so
/// it names whichever tree that shell last built), and the
/// CLI that actually spawns the resolver never read it — an identity computed
/// from it described a binary nobody ran.
pub fn launch_resolver_from(l: &LaunchResolverLadder<'_>) -> Option<PathBuf> {
    launch_resolver_rungs(l)
        .into_iter()
        .find_map(|(_, p)| p.filter(|p| p.is_file()))
}

/// Every rung of [`launch_resolver_from`], in order, with the path it would
/// answer (`None`: the rung has no input here — the variable is unset, there
/// is no checkout). [`launch_resolver_from`] is the first that is a file, so a
/// refusal built from this list names exactly the places the lookup tried.
pub fn launch_resolver_rungs(l: &LaunchResolverLadder<'_>) -> Vec<(&'static str, Option<PathBuf>)> {
    let here = l
        .near
        .map(|n| n.canonicalize().unwrap_or_else(|_| n.to_path_buf()))
        .and_then(|n| nros_build_paths::checkout_root_of(&n))
        .or_else(|| l.own_checkout.clone());
    vec![
        ("$NROS_LAUNCH_RESOLVE", l.explicit.clone()),
        (
            "this checkout's build",
            here.map(|h| launch_resolver_in_checkout(&h)),
        ),
        (
            "beside this nros (installed)",
            l.beside.map(|d| d.join(LAUNCH_RESOLVER)),
        ),
        (
            "the store",
            l.store
                .as_ref()
                .map(|s| s.join("bin").join(LAUNCH_RESOLVER)),
        ),
    ]
}

/// Why the resolver was not found, and how each road provides it:
/// the ONE text `nros sync` and `nros locate tool nros-launch-resolve` print.
///
/// `nros sync` used to say it "is not next to the `nros` binary", which is one
/// of four rungs, and named only the checkout roads. A CLI built outside the
/// layouts the ladder knows (into its own `--target-dir`, say) read that as "copy it
/// beside nros", and the `$NROS_LAUNCH_RESOLVE` override that serves exactly
/// that case went unmentioned.
pub fn launch_resolver_missing_help(l: &LaunchResolverLadder<'_>) -> String {
    let mut out = format!("`{LAUNCH_RESOLVER}` not found. Looked at, in order:\n");
    for (rung, path) in launch_resolver_rungs(l) {
        let seen = match path {
            Some(p) => format!("{} (no such file)", p.display()),
            None => "(not applicable here)".to_string(),
        };
        out.push_str(&format!("  {rung:<30} {seen}\n"));
    }
    out.push_str(concat!(
        "Provide it:\n",
        "  a nano-ros checkout:  ./scripts/bootstrap.sh, or by hand, in this order:\n",
        "                          1. git submodule update --init packages/cli/third-party/play_launch\n",
        "                          2. just setup-launch-resolve\n",
        "                          3. just setup-cli  (the play_launch pin is a build input of `nros`,\n",
        "                             so step 1 leaves the current `nros` STALE until it is rebuilt)\n",
        "  an installed nros:    the release asset ships it beside `nros`; re-run scripts/install.sh\n",
        "  built anywhere else:  export NROS_LAUNCH_RESOLVE=<path to nros-launch-resolve>",
    ));
    out
}

/// Where a consumer may WRITE a model it had to resolve itself, in the order
/// to try them.
///
/// `$NROS_MODEL_DIR` and `$OUT_DIR` are the build-provided homes. Neither is
/// guaranteed: a proc-macro only sees `OUT_DIR` when the crate has a build
/// script, and nano-ros entry crates deliberately have none — so a plain
/// `cargo build` of an entry has nowhere the build system chose. When a build
/// DID choose, that choice is the only candidate: failing to write where the
/// build said is an error worth seeing, not a reason to write elsewhere.
///
/// Otherwise the last resort is a per-user cache keyed by the bringup's
/// absolute path — and it is a LIST, because a cache directory is not
/// guaranteed to be writable either. Issue 1651 measured it: on the
/// self-hosted runner (a `--cap-drop ALL`, non-root container) `$HOME/.cache`
/// refused `create_dir_all`, so `nros::main!` failed with "Permission denied"
/// and the entry did not compile — a test asserting the macro resolves from
/// its inputs went red on an environment fact, not a code one. The temp dir is
/// the final rung. Nothing READS these cache paths (only the writer returns
/// the path it wrote), so trying several cannot split writer from reader.
fn model_write_dirs(bringup_dir: &Path) -> Vec<PathBuf> {
    let bringup_dir = &lexical(bringup_dir);
    let bringup_name = bringup_dir
        .file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("bringup"));
    if let Some(dir) = std::env::var_os("NROS_MODEL_DIR") {
        return vec![Path::new(&dir).join(&bringup_name)];
    }
    if let Some(dir) = std::env::var_os("OUT_DIR") {
        // Issue 0825 — the same path-keyed name the SEARCH side uses. The two
        // must move together: a writer and a reader disagreeing about this
        // directory is the shadowing bug with the roles swapped.
        return vec![
            Path::new(&dir)
                .join("nros")
                .join(build_scoped_dir(bringup_dir)),
        ];
    }
    let scoped = build_scoped_dir(bringup_dir);
    let mut bases = Vec::new();
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME") {
        bases.push(PathBuf::from(x));
    }
    if let Some(h) = std::env::var_os("HOME") {
        bases.push(PathBuf::from(h).join(".cache"));
    }
    bases.push(std::env::temp_dir());
    bases
        .into_iter()
        .map(|b| b.join("nano-ros/models").join(&scoped))
        .collect()
}

/// Is `model` one [`ensure_model`] resolved for itself (it sits in one of
/// `model_write_dirs`)? Such a model is current by construction -- resolved
/// from the inputs a moment ago, or reused while newer than every one -- and
/// carries the resolver's own version rather than the pin `nros sync` stamps,
/// so a provenance check written for sync's models does not apply to it. The
/// refusal marker still does.
pub fn is_self_resolved(bringup_dir: &Path, model: &Path) -> bool {
    let bringup_dir = &lexical(bringup_dir);
    let model = lexical(model);
    let Some(parent) = model.parent() else {
        return false;
    };
    model_write_dirs(bringup_dir).iter().any(|d| d == parent)
}

/// The first of [`model_write_dirs`] that can be created, or an error naming
/// every candidate and why each refused.
fn create_model_write_dir(bringup_dir: &Path) -> Result<PathBuf, String> {
    let mut refused = Vec::new();
    for dir in model_write_dirs(bringup_dir) {
        match std::fs::create_dir_all(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => refused.push(format!("create {}: {e}", dir.display())),
        }
    }
    Err(refused.join("; "))
}

/// Directory name that identifies a bringup inside a SHARED build output tree.
///
/// `<fnv1a(abs path)>-<dir name>`. The name alone is not an identifier: every
/// workspace in this repository calls its bringup `demo_bringup`, so a
/// name-keyed directory under `$OUT_DIR` — which cargo shares across every
/// test binary of a package — lets one test's model be read as another's
/// (issue 0825: a model with no `execution.tasks` silently erased sched tasks three
/// sibling tests had authored). The hash keeps the human-readable half for
/// anyone reading the directory, and makes collisions require an actual path
/// collision.
///
/// **Both the reader and the writer must call this.** They are the only two
/// places that spell the directory, and they are in this file for that reason.
fn build_scoped_dir(bringup_dir: &Path) -> String {
    let bringup_dir = &lexical(bringup_dir);
    let name = bringup_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bringup".to_string());
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bringup_dir.to_string_lossy().as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}-{name}")
}

/// Extension of the marker `nros sync` writes beside a model whose resolve it
/// REFUSED: `system_model.yaml` is refused by `system_model.refused`.
/// Spelled here, below every consumer, so the `nros::main!` proc-macro --
/// which cannot depend on the CLI's `model_gate` -- reads the same marker.
pub const REFUSED_MARKER_EXT: &str = "refused";

/// `<stem>.refused` beside `<stem>.yaml`.
pub fn refusal_marker(model: &Path) -> PathBuf {
    model.with_extension(REFUSED_MARKER_EXT)
}

/// The refusal marker on any rung of [`model_search_paths`], if one exists.
///
/// Every rung, not the one [`resolve_model_path`] would pick: a refused
/// resolve QUARANTINES the previous model, so the rung that holds the marker
/// no longer holds a file, and a search for the first existing file walks
/// past it.
pub fn refused_marker_for(bringup_dir: &Path, model_rel: &str) -> Option<PathBuf> {
    model_search_paths(bringup_dir, model_rel)
        .iter()
        .map(|c| refusal_marker(c))
        .find(|m| m.is_file())
}

/// Locate the model for `(bringup, model_rel)`, RESOLVING it from the bringup's
/// inputs when no build has produced one.
///
/// REFUSES when `nros sync` last refused this
/// model (a [`refused_marker_for`] marker exists). A refused resolve leaves no
/// model behind, so without this the branch below re-resolved one from the
/// inputs and a consumer built from a model its producer had just rejected
/// (the refusing check may be one only `nros sync` runs). The marker stays
/// until the next successful `nros sync` removes it.
///
/// The SystemModel became a build artifact; this closes the gap that
/// left. A consumer that only ever LOOKED for the artifact fails
/// with "SystemModel not found" whenever it runs without a build system that
/// ran the resolver first — which is what a plain `cargo build` of an entry
/// crate is. The inputs are always present; the artifact is derived from them,
/// so derive it.
///
/// Returns the model path and the input files a caller should register as
/// build dependencies (`system.toml` + the launch file), so a change to either
/// re-runs the consumer — the property that made touching an input a no-op
/// before.
pub fn ensure_model(
    bringup_dir: &Path,
    model_rel: &str,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let system_toml = bringup_dir.join("system.toml");
    let (launch_file, args) = model_rel_to_inputs(bringup_dir, model_rel)?.ok_or_else(|| {
        format!(
            "`{model_rel}` names no launch of bringup `{}` — expected \
             `config/system_model.yaml` (the default launch), `config/<stem>_model.yaml` \
             (for `<stem>.launch.xml`), or a `[[model]] out = …` declaration in {}",
            bringup_dir.display(),
            system_toml.display(),
        )
    })?;
    let launch_path = launch_dir(bringup_dir).join(&launch_file);
    let inputs = vec![system_toml.clone(), launch_path.clone()];

    if let Some(marker) = refused_marker_for(bringup_dir, model_rel) {
        let why = std::fs::read_to_string(&marker).unwrap_or_default();
        return Err(format!(
            // phase-460 W1
            "`nros configure` refused the last resolve of `{model_rel}` (marker `{}`):\n  {}\n  \
             Fix the input it names and run `nros configure`; a consumer does not \
             re-resolve past a refusal.",
            marker.display(),
            why.trim().replace('\n', "\n  ")
        ));
    }

    // A model a build already produced wins: cmake / nros-build resolve into
    // NROS_MODEL_DIR or OUT_DIR before invoking cargo, and re-resolving here
    // would duplicate that work — and could disagree with it.
    let found = resolve_model_path(bringup_dir, model_rel);
    if found.is_file() {
        // Issue 0495 — a BUILD-PRODUCED model is itself a rebuild dependency.
        //
        // This branch does not own the file: some other producer wrote it and
        // may rewrite it with different content without touching `system.toml`
        // or the launch XML (a `nros sync` on a newer CLI, a different
        // resolver, an expert `MODEL` override). A consumer that tracked only
        // the inputs then compiles against a model it cannot notice changing —
        // the museum-binary shape, and what made `rebuilds_on_model_touch`
        // fail: the macro READ this path and never registered it, while the
        // module's own contract is "every file the macro read".
        //
        // Deliberately NOT symmetric with the self-resolved branch below, which
        // must keep excluding its artifact — see the comment there.
        let mut inputs = inputs;
        inputs.push(found.clone());
        return Ok((found, inputs));
    }

    if !launch_path.is_file() {
        return Err(format!(
            "cannot resolve `{model_rel}`: its launch file `{}` does not exist",
            launch_path.display()
        ));
    }
    let resolver = launch_resolver_bin_near(Some(&launch_path)).ok_or_else(|| {
        // phase-447 A1 — the INSTALLED remedy comes first. Both remedies used to
        // name a checkout, which is exactly the audience that cannot act on
        // them: a release now ships this binary beside `nros` and fronts it at
        // `$NROS_HOME/bin`, so a toolchain missing it is one that predates that
        // or was installed by hand, and reinstalling is the fix. Never through
        // $PATH: issue 0285.
        "cannot resolve the SystemModel: `nros-launch-resolve` not found. A released \
         toolchain ships it beside `nros` and fronts it at `$NROS_HOME/bin`, so \
         re-running the installer gets you one. From a checkout: \
         `./scripts/bootstrap.sh` (contributors: `just setup-launch-resolve`). Either \
         way, `$NROS_LAUNCH_RESOLVE` points at one explicitly. (Never resolved \
         through $PATH — a stale copy there resolves with an older schema.)"
            .to_string()
    })?;

    let out_dir = create_model_write_dir(bringup_dir)?;
    let out = out_dir.join(
        Path::new(model_rel)
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("system_model.yaml")),
    );

    // A model this consumer resolved EARLIER is reusable while it is newer than
    // every input. Without this check the macro re-resolves on every
    // invocation, rewrites the file, and the fresh mtime makes cargo consider
    // the entry dirty forever — an unconditional rebuild that looks like a
    // caching bug in cargo. (Observed exactly that: three consecutive
    // `cargo check`s each re-checked the entry with nothing edited.)
    if is_fresh(&out, &inputs) {
        // phase-486 W1 — the overlay is a function of `system.toml` alone, and
        // write-if-changed, so writing it on the fresh path too costs nothing
        // and gives a model resolved before W1 its overlay without a re-resolve.
        crate::overlay::write_beside(&out, &system_toml)?;
        return Ok((out, inputs));
    }

    let mut cmd = std::process::Command::new(&resolver);
    cmd.arg(&launch_path);
    for (k, v) in &args {
        cmd.arg(format!("{k}:={v}"));
    }
    // A per-target model resolves for its target, so the resolver folds in
    // that target's platform file (issue 2601).
    let cfg = crate::system_launch::SystemLaunch::read(&bringup_dir.join("system.toml"))?;
    if let Some((_, target)) = target_split_of(&cfg, model_rel) {
        cmd.arg("--target").arg(target);
    }
    // phase-531 W3 — a generated launch tree resolves from its mirror root.
    cmd.arg("--bringup-root")
        .arg(launch_root(bringup_dir))
        .arg("--system")
        .arg(resolve_system_toml(bringup_dir))
        .arg("-o")
        .arg(&out);
    let output = cmd
        .output()
        .map_err(|e| format!("spawn {}: {e}", resolver.display()))?;
    if !output.status.success() {
        return Err(format!(
            "nros-launch-resolve failed for `{}`:\n{}",
            launch_path.display(),
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    // phase-486 W1 — every model this function writes gets its overlay.
    crate::overlay::write_beside(&out, &system_toml)?;
    // The SELF-RESOLVED model is deliberately NOT added to `inputs`: the caller
    // registers those as build dependencies, and an artifact this function may
    // rewrite is exactly the wrong thing to depend on — that is the perpetual
    // rebuild the `is_fresh` check above exists to prevent. The INPUTS are what
    // decide whether the consumer is stale.
    //
    // Issue 0495 — the BUILD-PRODUCED branch above IS tracked, and the asymmetry
    // is the point: there this function is a reader of someone else's artifact,
    // here it is the writer. Only a writer can loop on its own output.
    Ok((out, inputs))
}

/// True when `path` exists and is at least as new as every file in `inputs`.
fn is_fresh(path: &Path, inputs: &[PathBuf]) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(when) = meta.modified() else {
        return false;
    };
    inputs.iter().all(|i| {
        std::fs::metadata(i)
            .and_then(|m| m.modified())
            .map(|t| t <= when)
            .unwrap_or(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing resolver in a checkout names the three steps in the order
    /// that works: init the play_launch submodule, build the resolver, then
    /// rebuild `nros`, whose source stamp the submodule pin is part of.
    #[test]
    fn the_missing_resolver_help_states_the_setup_order() {
        let help = launch_resolver_missing_help(&LaunchResolverLadder::default());
        let at = |needle: &str| {
            help.find(needle)
                .unwrap_or_else(|| panic!("`{needle}` not in:\n{help}"))
        };
        let init = at("git submodule update --init packages/cli/third-party/play_launch");
        let resolve = at("setup-launch-resolve\n");
        let cli = at("setup-cli  (");
        assert!(init < resolve && resolve < cli, "{help}");
        assert!(help.contains("STALE"), "{help}");
    }

    /// Issue 2862 -- the workspace a bringup belongs to, every rung. On main
    /// the rule was "the grandparent", so the nested bringup answered
    /// `<ws>/src` and its launch and model were looked for under
    /// `<ws>/src/build/nros/`.
    #[test]
    fn the_workspace_root_of_a_bringup_is_found_by_structure() {
        let dir = std::env::temp_dir().join(format!("nros-ws-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.as_path();
        let mk = |rel: &str| std::fs::create_dir_all(t.join(rel)).unwrap();
        let touch = |rel: &str| std::fs::write(t.join(rel), "").unwrap();
        // A conventional workspace, and one nested bringup in it.
        mk("ws/src/demo_bringup");
        mk("ws/src/test_bringup/unit_test");
        // A `src/` inside a package is not the workspace's.
        mk("ws/src/pkg/src/inner_bringup");
        touch("ws/src/pkg/package.xml");
        // The marker wins over a nearer `src/`.
        mk("marked/src/group/src/b");
        touch("marked/.colcon_workspace");
        // A marker whose `src/` does not hold the bringup is not its root.
        mk("decoy/other/src/b");
        touch("decoy/.colcon_workspace");
        // A flat layout: no `src/`, no marker.
        mk("flat/demo_bringup");
        // GitHub #7652 -- a bringup outside `src/` in a marked workspace, and
        // the same workspace cloned under a `~/src`: the marker is nearer.
        mk("proj/images/spike");
        touch("proj/.colcon_workspace");
        mk("home3/src/proj/images/spike");
        touch("home3/src/proj/.colcon_workspace");
        let cases: [(&str, Option<&str>); 9] = [
            ("ws/src/demo_bringup", Some("ws")),
            ("ws/src/test_bringup/unit_test", Some("ws")),
            ("ws/src/test_bringup/../test_bringup/unit_test", Some("ws")),
            ("ws/src/pkg/src/inner_bringup", Some("ws")),
            ("marked/src/group/src/b", Some("marked")),
            ("decoy/other/src/b", Some("decoy/other")),
            ("flat/demo_bringup", None),
            ("proj/images/spike", Some("proj")),
            ("home3/src/proj/images/spike", Some("home3/src/proj")),
        ];
        for (rel, want) in cases {
            let got = workspace_root(&t.join(rel));
            match want {
                Some(w) => assert_eq!(got.as_deref(), Ok(t.join(w).as_path()), "{rel}"),
                None => {
                    let e = got.expect_err(rel);
                    assert!(e.contains(".colcon_workspace") && e.contains("src/"), "{e}");
                }
            }
        }
        // GitHub #6616 -- never above the nano-ros checkout holding the bringup,
        // whether the clone sits under a `src/` or is itself named `src`.
        for clone in ["home/src/nano-ros", "home2/src"] {
            mk(&format!("{clone}/packages/core/nros-core"));
            touch(&format!("{clone}/{}", nros_build_paths::CHECKOUT_MARKER));
            mk(&format!("{clone}/examples/demo_bringup"));
            let e = workspace_root(&t.join(clone).join("examples/demo_bringup")).expect_err(clone);
            assert!(e.contains(".colcon_workspace"), "{e}");
            // A workspace inside the checkout still answers.
            mk(&format!("{clone}/examples/ws/src/b"));
            assert_eq!(
                workspace_root(&t.join(clone).join("examples/ws/src/b")),
                Ok(t.join(clone).join("examples/ws"))
            );
        }
        // The rules that place build output ask it.
        assert_eq!(
            generated_launch_root(&t.join("ws/src/test_bringup/unit_test")),
            Some(t.join("ws/build/nros/launch/unit_test"))
        );
        assert_eq!(generated_launch_root(&t.join("flat/demo_bringup")), None);
        assert_eq!(
            generated_launch_root(&t.join("proj/images/spike")),
            Some(t.join("proj/build/nros/launch/spike"))
        );
        let paths = model_search_paths(&t.join("ws/src/test_bringup/unit_test"), "config/m.yaml");
        assert!(
            paths.contains(&t.join("ws/build/nros/models/unit_test/m.yaml")),
            "{paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.starts_with(t.join("ws/src/build"))),
            "no candidate under src/build: {paths:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Issue 2767 -- the folding itself, every component shape.
    #[test]
    fn lexical_folds_dot_and_dot_dot() {
        let cases = [
            ("/ws/src/entry/../demo_bringup", "/ws/src/demo_bringup"),
            ("/ws/src/./demo_bringup/", "/ws/src/demo_bringup"),
            ("/ws/src/demo_bringup", "/ws/src/demo_bringup"),
            ("/..", "/"),
            ("../a/../b", "../b"),
            ("a/..", "."),
            ("../../x", "../../x"),
        ];
        for (input, want) in cases {
            assert_eq!(lexical(Path::new(input)), PathBuf::from(want), "{input}");
        }
    }

    // Issue 2767 -- a bringup spelled through its sibling entry
    // (`<ws>/src/zephyr_entry/../demo_bringup`, a hand-written west entry's
    // own spelling) finds the same generated launch tree, the same recorded
    // input and the same model candidates as the folded spelling. Before, its
    // grandparent was `<ws>/src/zephyr_entry`, and every one of these pointed
    // under the entry.
    #[test]
    fn an_entry_relative_bringup_resolves_like_the_folded_one() {
        let tmp = std::env::temp_dir().join(format!("nros-lexical-{}", std::process::id()));
        let ws = tmp.join("ws");
        let bringup = ws.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(ws.join("src/zephyr_entry")).unwrap();
        std::fs::write(bringup.join("system.toml"), "[system]\n").unwrap();
        let generated = ws.join("build/nros/launch/demo_bringup/launch");
        std::fs::create_dir_all(&generated).unwrap();
        std::fs::write(generated.join("system.launch.xml"), "<launch/>\n").unwrap();

        let spelled = ws.join("src/zephyr_entry/../demo_bringup");
        let rel = Path::new("launch/system.launch.xml");
        assert_eq!(
            generated_launch_root(&spelled),
            generated_launch_root(&bringup)
        );
        assert_eq!(
            launch_root(&spelled),
            ws.join("build/nros/launch/demo_bringup")
        );
        assert!(
            recorded_input_path(&spelled, rel).is_file(),
            "the recorded input is found"
        );
        // Under the env lock: the candidates read NROS_MODEL_DIR and OUT_DIR,
        // which other tests here set.
        with_env(&[], || {
            assert_eq!(
                model_search_paths(&spelled, "config/system_model.yaml"),
                model_search_paths(&bringup, "config/system_model.yaml"),
            );
        });
        assert_eq!(build_scoped_dir(&spelled), build_scoped_dir(&bringup));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Issue 2711 -- a ladder that fell past an empty checkout rung says so,
    /// names the rung that answered, and names the command; one that found
    /// this checkout's own build says nothing.
    #[test]
    fn a_fallthrough_past_the_checkout_rung_is_named() {
        let own = launch_resolver_in_checkout(Path::new("/no/such/checkout"));
        let store = PathBuf::from("/store/bin").join(LAUNCH_RESOLVER);
        let rungs = vec![
            ("$NROS_LAUNCH_RESOLVE", None),
            ("this checkout's build", Some(own.clone())),
            (
                "beside this nros (installed)",
                Some(PathBuf::from("/x").join(LAUNCH_RESOLVER)),
            ),
            ("the store", Some(store.clone())),
        ];
        let note = fallthrough_note(&rungs, &store).expect("fell through");
        assert!(note.contains(&own.display().to_string()), "{note}");
        assert!(note.contains("(the store)"), "{note}");
        assert!(note.contains("setup-launch-resolve"), "{note}");
        assert_eq!(
            fallthrough_note(&rungs, &own),
            None,
            "found the checkout's own"
        );
        let no_checkout = vec![
            ("this checkout's build", None),
            ("the store", Some(store.clone())),
        ];
        assert_eq!(
            fallthrough_note(&no_checkout, &store),
            None,
            "no checkout, no note"
        );
    }

    // Env is process-global, so these run under one lock and restore what they
    // set — a leaked NROS_MODEL_DIR would silently reorder every later test.
    fn with_env<T>(pairs: &[(&str, Option<&str>)], f: impl FnOnce() -> T) -> T {
        use std::sync::{Mutex, OnceLock};
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        // `unwrap_or_else(into_inner)`, not `unwrap()`: this guards env, not
        // data, so a panicking test leaves nothing inconsistent — but poisoning
        // makes every LATER test fail with `PoisonError` instead of its own
        // assertion. One real failure read as five (phase-336 W7).
        let _g = LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved: Vec<(String, Option<std::ffi::OsString>)> = pairs
            .iter()
            .map(|(k, _)| ((*k).to_string(), std::env::var_os(k)))
            .collect();
        for (k, v) in pairs {
            match v {
                Some(v) => unsafe { std::env::set_var(k, v) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        let out = f();
        for (k, v) in saved {
            match v {
                Some(v) => unsafe { std::env::set_var(&k, v) },
                None => unsafe { std::env::remove_var(&k) },
            }
        }
        out
    }

    /// phase-460 W1 follow-up -- a refused `nros sync` quarantines the model
    /// and leaves a marker on its rung. `ensure_model` used to find no file
    /// there and resolve one itself, so `nros::main!` and `nros build`
    /// compiled against a model its producer had refused. It refuses now, on
    /// whichever rung holds the marker; without one it does not.
    #[test]
    fn a_refused_model_is_not_re_resolved_past_its_marker() {
        let root = std::env::temp_dir().join(format!(
            "nros-refused-marker-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let bringup = root.join("src").join("demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let rel = "config/system_model.yaml";
        with_env(&[("NROS_MODEL_DIR", None), ("OUT_DIR", None)], || {
            let launch = model_rel_to_inputs(&bringup, rel).unwrap().unwrap().0;
            std::fs::write(bringup.join("launch").join(launch), "<launch/>\n").unwrap();
            let refused = |r: &Result<(PathBuf, Vec<PathBuf>), String>| matches!(r, Err(e) if e.contains("refused the last resolve"));

            let without = ensure_model(&bringup, rel);
            assert!(!refused(&without), "no marker, no refusal: {without:?}");

            // The sync rung (`<ws>/build/nros/models/<bringup>/`), holding the
            // marker and NO model -- the shape quarantine leaves.
            let rung = root
                .join("build/nros/models/demo_bringup")
                .join("system_model.yaml");
            std::fs::create_dir_all(rung.parent().unwrap()).unwrap();
            std::fs::write(
                refusal_marker(&rung),
                "check: contract-check\ninput: system.toml\n",
            )
            .unwrap();
            assert_eq!(
                refused_marker_for(&bringup, rel),
                Some(refusal_marker(&rung))
            );
            let with = ensure_model(&bringup, rel);
            assert!(refused(&with), "{with:?}");
            let msg = with.unwrap_err();
            assert!(
                msg.contains("contract-check") && msg.contains("nros configure"),
                "{msg}"
            );
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn committed_location_is_the_fallback() {
        with_env(&[("NROS_MODEL_DIR", None), ("OUT_DIR", None)], || {
            let p = resolve_model_path(
                Path::new("/ws/src/demo_bringup"),
                "config/system_model.yaml",
            );
            assert_eq!(
                p,
                PathBuf::from("/ws/src/demo_bringup/config/system_model.yaml")
            );
        });
    }

    #[test]
    fn build_output_outranks_committed_and_drops_the_config_level() {
        with_env(
            &[("NROS_MODEL_DIR", None), ("OUT_DIR", Some("/build/out"))],
            || {
                let c = model_search_paths(
                    Path::new("/ws/src/demo_bringup"),
                    "config/system_model.yaml",
                );
                // Issue 0825 — the rung is keyed on the bringup's PATH, so the
                // directory carries a hash. Asserted through the same function
                // the production code calls, because the POINT is that the two
                // sides agree; a literal here would let them drift apart while
                // this test stayed green.
                assert_eq!(
                    c[0],
                    PathBuf::from("/build/out/nros")
                        .join(build_scoped_dir(Path::new("/ws/src/demo_bringup")))
                        .join("system_model.yaml")
                );
                assert!(
                    c[0].to_string_lossy().contains("demo_bringup"),
                    "the readable half survives: {}",
                    c[0].display()
                );
                assert_eq!(c[1], PathBuf::from("/build/out/nros/system_model.yaml"));
                // phase-330 W4/W7 inserted the two build-root rungs BETWEEN the
                // OUT_DIR candidates and the committed path, and this positional
                // test was not moved with them — it asserted the committed path
                // at `c[2]` and had been red ever since. Asserting the whole
                // ORDER rather than three indices is the point of the test, so
                // it now names every rung; a new one inserted in the middle
                // fails here loudly instead of shifting an index nobody checks.
                assert_eq!(
                    c[2],
                    PathBuf::from("/ws/build/nros/models/demo_bringup/system_model.yaml"),
                    "the workspace build root (<ws>/build/nros/models/<bringup>/) \
                     must outrank the committed config path"
                );
                assert_eq!(
                    c[3],
                    PathBuf::from(
                        "/ws/src/demo_bringup/build/nros/models/demo_bringup/system_model.yaml"
                    ),
                    "the standalone/self-bringup build root must also outrank the \
                     committed config path"
                );
                assert_eq!(
                    c[4],
                    PathBuf::from("/ws/src/demo_bringup/config/system_model.yaml"),
                    "the committed config path stays LAST — the model is a build \
                     artifact (phase-330 W4), so every build output outranks it"
                );
            },
        );
    }

    #[test]
    fn two_bringups_of_the_same_name_do_not_share_an_out_dir_slot() {
        // Issue 0825. `$OUT_DIR` is per-crate for a build script but SHARED by
        // every test binary of a package, and every workspace here names its
        // bringup `demo_bringup`. When the rung was keyed on that name, one
        // test's model was read as another's: the reader got a model with no
        // `execution.tasks`, and `apply_model_execution` erased the sched tasks the
        // fixture had authored. Three sibling tests failed on a file they never
        // touched.
        with_env(
            &[("NROS_MODEL_DIR", None), ("OUT_DIR", Some("/build/out"))],
            || {
                let a = model_search_paths(
                    Path::new("/ws-a/src/demo_bringup"),
                    "config/system_model.yaml",
                );
                let b = model_search_paths(
                    Path::new("/ws-b/src/demo_bringup"),
                    "config/system_model.yaml",
                );
                assert_ne!(
                    a[0], b[0],
                    "same NAME, different PATH — these must not resolve to one file"
                );
            },
        );
    }

    #[test]
    fn the_writer_and_the_reader_agree_on_the_out_dir_slot() {
        // The other half of 0825: a fix applied to only one side turns a
        // shadowing bug into a never-found bug. This is the shape CLAUDE.md
        // names — one helper, not a second spelling.
        with_env(
            &[("NROS_MODEL_DIR", None), ("OUT_DIR", Some("/build/out"))],
            || {
                let bringup = Path::new("/ws/src/demo_bringup");
                let written = model_write_dirs(bringup)[0].join("system_model.yaml");
                let searched = model_search_paths(bringup, "config/system_model.yaml");
                assert_eq!(
                    written, searched[0],
                    "what the writer writes must be what the reader reads first"
                );
            },
        );
    }

    /// A fresh per-test directory under the temp dir, removed when dropped.
    fn scratch_dir(tag: &str) -> crate::test_scratch::Scratch {
        crate::test_scratch::Scratch::new(tag)
    }

    // Issue 1651 — an unwritable per-user cache must not fail the resolve. A
    // regular FILE stands in for `$HOME`, so `create_dir_all` under it fails
    // even when the test runs as root (a permission bit would not).
    #[test]
    fn an_unwritable_cache_falls_back_to_the_temp_dir() {
        let td = scratch_dir("cache-fallback");
        let not_a_dir = td.join("home-is-a-file");
        std::fs::write(&not_a_dir, b"").unwrap();
        let bringup = td.join("ws/src/demo_bringup");
        let got = with_env(
            &[
                ("NROS_MODEL_DIR", None),
                ("OUT_DIR", None),
                ("XDG_CACHE_HOME", None),
                ("HOME", Some(not_a_dir.to_str().unwrap())),
            ],
            || create_model_write_dir(&bringup),
        )
        .expect("the temp-dir rung must catch an unwritable cache");
        assert!(
            got.starts_with(std::env::temp_dir()),
            "expected the temp-dir rung, got {}",
            got.display()
        );
        let _ = std::fs::remove_dir_all(&got);
        // The rung made `nano-ros/models/` above it too. Remove each only if
        // it is now empty: another process on this host may be using it.
        for up in got.ancestors().skip(1).take(2) {
            let _ = std::fs::remove_dir(up);
        }
    }

    // ...but a location the BUILD chose is the only candidate: writing
    // elsewhere would hide a misconfigured build behind a model nobody asked for.
    #[test]
    fn a_build_chosen_model_dir_is_not_silently_replaced() {
        let td = scratch_dir("model-dir-strict");
        let not_a_dir = td.join("model-dir-is-a-file");
        std::fs::write(&not_a_dir, b"").unwrap();
        let bringup = td.join("ws/src/demo_bringup");
        let r = with_env(
            &[
                ("NROS_MODEL_DIR", Some(not_a_dir.to_str().unwrap())),
                ("OUT_DIR", None),
            ],
            || create_model_write_dir(&bringup),
        );
        assert!(
            r.is_err(),
            "an unwritable NROS_MODEL_DIR must be an error, got {r:?}"
        );
        let _ = std::fs::remove_dir_all(&td);
    }

    #[test]
    fn shared_model_dir_outranks_out_dir() {
        with_env(
            &[
                ("NROS_MODEL_DIR", Some("/build/nros")),
                ("OUT_DIR", Some("/build/out")),
            ],
            || {
                let c = model_search_paths(Path::new("/ws/b"), "config/system_model.yaml");
                assert_eq!(c[0], PathBuf::from("/build/nros/b/system_model.yaml"));
                assert_eq!(c[1], PathBuf::from("/build/nros/system_model.yaml"));
            },
        );
    }

    #[test]
    fn variant_models_keep_their_own_name() {
        with_env(&[("NROS_MODEL_DIR", Some("/b")), ("OUT_DIR", None)], || {
            let c = model_search_paths(Path::new("/ws/b"), "config/talker_model.yaml");
            assert_eq!(c[0], PathBuf::from("/b/b/talker_model.yaml"));
        });
    }

    /// The in-tree bringups whose `[image.*]` tables carry `args`.
    fn arg_bound_bringups() -> Vec<PathBuf> {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        ["c", "mixed"]
            .iter()
            .map(|ws| {
                repo.join("examples/workspaces")
                    .join(ws)
                    .join("src/demo_bringup")
            })
            .collect()
    }

    /// Two images of one multi-host system must not resolve to ONE model.
    ///
    /// Issue 1136. `linux_robot1` and `linux_robot2` differ in exactly one
    /// thing — `args = { host = … }`, emitted as `LAUNCH_ARGS host=…` — and
    /// that single difference is what picks the per-host `[[model]]` variant.
    /// Drop it anywhere along the chain and both images resolve the whole
    /// system: two binaries, one program, no error. phase-405 W1 dropped it at
    /// the cmake end, where the loss was loud (a missing "source file"); this
    /// asserts the half where it would be SILENT.
    #[test]
    fn per_host_images_resolve_to_distinct_models() {
        let mut bound = 0;
        for bringup in arg_bound_bringups() {
            let raw = std::fs::read_to_string(bringup.join("system.toml"))
                .unwrap_or_else(|e| panic!("{}: {e}", bringup.display()));
            let doc: toml::Table = raw.parse().expect("system.toml parses");
            let images = doc
                .get("image")
                .and_then(|i| i.as_table())
                .expect("[image.*] tables");

            let mut seen: Vec<(String, String)> = Vec::new();
            for (name, img) in images {
                let Some(args) = img.get("args").and_then(|a| a.as_table()) else {
                    continue;
                };
                bound += 1;
                let launch = img.get("launch").and_then(|v| v.as_str());
                let pairs: Vec<(String, String)> = args
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect();
                let rel = launch_to_model_rel(&bringup, launch, &pairs)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));

                // The binding must CHANGE the answer, not merely be accepted.
                let unbound = launch_to_model_rel(&bringup, launch, &[])
                    .unwrap_or_else(|e| panic!("{name} unbound: {e}"));
                assert_ne!(
                    rel,
                    unbound,
                    "{}: image `{name}` binds {pairs:?} and still resolves the \
                     unbound model — the binding reaches nothing",
                    bringup.display(),
                );
                if let Some((other, _)) = seen.iter().find(|(_, r)| *r == rel) {
                    panic!(
                        "{}: images `{other}` and `{name}` both resolve `{rel}` — \
                         two per-host images are one program",
                        bringup.display(),
                    );
                }
                seen.push((name.clone(), rel));
            }
        }
        // A sweep over nothing passes. Both workspaces declare a robot1/robot2
        // pair, so anything under four means the tables moved and this test
        // stopped asking the question.
        assert!(
            bound >= 4,
            "expected >= 4 arg-bound images in-tree, found {bound}"
        );
    }

    #[test]
    fn missing_everywhere_reports_the_committed_path() {
        with_env(
            &[
                ("NROS_MODEL_DIR", Some("/nope")),
                ("OUT_DIR", Some("/nope2")),
            ],
            || {
                let p = resolve_model_path(Path::new("/ws/b"), "config/system_model.yaml");
                assert_eq!(p, PathBuf::from("/ws/b/config/system_model.yaml"));
            },
        );
    }

    /// Issue 3084 -- the per-target model name round-trips, and a name with
    /// no dot in its stem is never read as a split.
    #[test]
    fn a_target_split_name_round_trips() {
        let split = target_model_rel("config/system_model.yaml", "zephyr");
        assert_eq!(split, "config/system_model.zephyr.yaml");
        assert_eq!(
            split_target_model_rel(&split),
            (
                "config/system_model.yaml".to_string(),
                Some("zephyr".to_string())
            )
        );
        assert_eq!(
            split_target_model_rel("config/system_model.yaml"),
            ("config/system_model.yaml".to_string(), None)
        );
        // A quarantined model is not a split (`-` is no target character).
        assert_eq!(
            split_target_model_rel("config/x_model.refused-20261202T000000Z.yaml").1,
            None
        );
    }

    /// GitHub #6808 -- a declared model is never a split, whatever its name
    /// looks like and whatever file sits beside it; a split of it is one.
    #[test]
    fn a_declared_model_is_never_a_target_split() {
        let cfg = crate::system_launch::SystemLaunch::from_toml_str(
            "[[model]]\nlaunch = \"system.launch.xml\"\nout = \"system_model.vp.yaml\"\n",
        )
        .unwrap();
        let split = |rel: &str| target_split_of(&cfg, rel);
        assert_eq!(split("config/system_model.vp.yaml"), None);
        assert_eq!(split("config/system_model.yaml"), None);
        let of = |base: &str, t: &str| Some((base.to_string(), t.to_string()));
        assert_eq!(
            split("config/system_model.vp.freertos.yaml"),
            of("config/system_model.vp.yaml", "freertos")
        );
        assert_eq!(
            split("system_model.freertos.yaml"),
            of("system_model.yaml", "freertos")
        );
    }

    /// Issue 3084 -- a split model has the inputs of the model it splits, so
    /// a consumer addressed by its path can still resolve it.
    #[test]
    fn a_split_model_has_the_inputs_of_the_one_it_splits() {
        let dir = scratch_dir("split-inputs");
        let b = dir.as_path();
        std::fs::write(
            b.join("system.toml"),
            "[[model]]\nlaunch = \"multi.launch.xml\"\nout = \"robot1_model.yaml\"\nargs = { host = \"robot1\" }\n",
        )
        .unwrap();
        assert_eq!(
            model_rel_to_inputs(b, "config/robot1_model.zephyr.yaml").unwrap(),
            Some((
                "multi.launch.xml".to_string(),
                vec![("host".to_string(), "robot1".to_string())]
            ))
        );
        assert_eq!(
            model_rel_to_inputs(b, "config/system_model.nuttx.yaml").unwrap(),
            Some(("system.launch.xml".to_string(), Vec::new()))
        );
    }

    /// Issue 3084 -- a non-host image reads its target's model only when sync
    /// wrote one; the host target, and no target, always read the shared one.
    #[test]
    fn the_target_model_is_picked_only_when_sync_split_it() {
        let dir = scratch_dir("split-pick");
        let b = dir.as_path();
        std::fs::create_dir_all(b.join("config")).unwrap();
        std::fs::write(b.join("system.toml"), "").unwrap();
        let base = "config/system_model.yaml";
        assert_eq!(select_target_model(b, base, Some("zephyr")), base);
        std::fs::write(b.join("config/system_model.zephyr.yaml"), "").unwrap();
        assert_eq!(
            select_target_model(b, base, Some("zephyr")),
            "config/system_model.zephyr.yaml"
        );
        assert_eq!(select_target_model(b, base, Some("freertos")), base);
        assert_eq!(select_target_model(b, base, Some(HOST_SCHED_TARGET)), base);
        assert_eq!(select_target_model(b, base, None), base);
        assert_eq!(
            launch_to_model_rel_for_target(b, None, &[], Some("zephyr")).unwrap(),
            "config/system_model.zephyr.yaml"
        );
    }
}
