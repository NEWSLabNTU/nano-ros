//! `nros::main!()` proc-macro implementation.
//!
//! Replaces the legacy Entry pkg `build.rs + include!()` shape with a
//! one-line `main.rs`. Four forms (per design-doc §11.6):
//!
//! ```ignore
//! nros::main!();                                          // single-node self-bringup
//! nros::main!(launch = "demo_bringup");                   // multi-node, default launch
//! nros::main!(launch = "demo_bringup:sim.launch.xml");    // multi-node, explicit file
//! nros::main!(launch = "Y:Z.xml", args = [("k", "v")]);
//! ```
//!
//! The old Form 2, `nros::main!(board = X)`, is RETIRED and is a compile
//! error naming the board descriptor's `[board.entry] type`.
//!
//! Form 1 reads `[package.metadata.nros.entry] deploy = "<board>"` from
//! the Entry pkg's own `Cargo.toml` and maps the board key to a board
//! crate via a small lookup table. Forms 3+ resolve the bringup pkg
//! through the N.10 workspace pkg-index, walk the N.11 launch.xml
//! parser, and emit one `<pkg_ident>::register(runtime)?;` call per
//! `<node pkg=… exec=…>` entry.
//!
//! ## Rebuild-correctness workaround
//!
//! Stable Rust proc-macros can't use the unstable
//! `proc_macro::tracked_path::path()` API. Instead we emit
//! `const _: &[u8] = include_bytes!("/abs/path");` for every file the
//! macro read (launch.xml, every `package.xml` the pkg-index walked,
//! the bringup's `system.toml`). Cargo's `include_bytes!` is tracked,
//! so touching any of these files invalidates the Entry pkg's
//! compilation cache.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use nros_entry_lower::{LoweredNode, NodeIdentity, QosOverride};
use nros_orchestration_ir::{CallbackGroupDecl, ResolvedSchedTaskTable, resolve_sched_tasks};
use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::{
    Expr, ExprLit, Ident, Lit, LitStr, Path as SynPath, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
    punctuated::Punctuated,
};

/// The diagnostic for the retired `nros::main!(board = X)` (Form 2).
///
/// phase-484 W8c. Shared by the parser and its unit test so the wording is
/// asserted where it is written.
// user-surface: table
pub(crate) const RETIRED_BOARD_ARG: &str = "nros::main!: `board = ` is retired. \
     Write `nros::main!()` and state the board in the leaf's `system.toml` \
     (`[image.<id>] board = \"<board>\"`); a board of your own states its type in \
     its `nros-board.toml` as `[board.entry] type = \"::my_board::MyBoard\"`, which \
     `nros build` hands to the entry.";

/// Parsed `nros::main!(...)` argument set.
///
/// Each form maps to a different population of these fields:
///   - Form 1 (no args): all `None`.
///   - Form 2 (`board = X`): RETIRED (phase-484 W8c) — a compile error.
///   - Form 3 (`launch = "Y"`): `launch = Some("Y")`, board derived
///     from `[package.metadata.nros.entry] deploy`.
///   - Form 4 (launch + args): both populated.
#[derive(Default)]
struct MainArgs {
    /// `"<bringup_pkg>"` or `"<bringup_pkg>:<file.launch.xml>"`. None
    /// triggers the single-node self-bringup path (emit
    /// `<this_pkg>::register(runtime)?;`).
    launch: Option<LitStr>,
    /// RFC-0052 / phase-296 R2 — `model = "<bringup_pkg>"` or
    /// `model = "<bringup_pkg>:<file.yaml>"` (default file
    /// `config/system_model.yaml`). The CANONICAL path: bake from a
    /// resolved SystemModel committed in the bringup pkg
    /// instead of re-parsing launch XML + system.toml. Mutually exclusive
    /// with `launch`.
    model: Option<LitStr>,
    /// `args = [("k", "v"), ...]`. Forwarded to the launch parser as
    /// argument overrides.
    args: Vec<(String, String)>,
    /// issue 0274 — `spin = "forever"`: hosted deploys spin unbounded
    /// instead of the `NROS_ENTRY_SPIN_MS`-gated bounded spin (whose
    /// unset default is register-and-exit, a production-entry trap). A
    /// positive `NROS_ENTRY_SPIN_MS` still bounds it (issue 1439).
    spin_forever: bool,
    /// Phase 216.B.4 — `custom_tasks = [adc_sample, ui_redraw]`. Each
    /// ident becomes an extra `#[task]` trampoline inside the
    /// generated `mod __nros_app` body when the dispatched framework
    /// is RTIC. `None` = not supplied (the default — no extra tasks).
    /// `Some(vec![])` = supplied as an empty list (still no extra
    /// tasks, but the key was present — distinguished so the
    /// OwnedSpin misuse error fires even on `[]`).
    custom_tasks: Option<Vec<Ident>>,
    /// Span of the `custom_tasks` key, retained for diagnostics when
    /// rejecting the key under a non-RTIC framework.
    custom_tasks_span: Option<Span>,
    /// phase-366 W7.a / RFC-0077 — `panic = "platform" | "halt" | "own"`.
    ///
    /// The image's ending, declared in the entry's own vocabulary. Resolved
    /// HERE, when the macro expands, not at link time: Rust has no overridable
    /// `#[panic_handler]`, so exactly one provider must be chosen before rustc
    /// runs, and `own` is what suppresses emission at that same point.
    panic: PanicPolicy,
    /// RFC-0065 D5 amendment (2026-10-24) — `before_boot = path::to_fn`.
    ///
    /// A function the entry calls FIRST, before the board boots, typed
    /// `fn() -> Result<(), &'static str>`. It is the declared escape for the
    /// commonest reason to materialise an entry (one step before the runtime
    /// starts), so the macro keeps doing everything else and the launch file
    /// still reaches the entry. An `Err` becomes
    /// `RuntimeError::BeforeBoot` and the board's failure exit.
    before_boot: Option<SynPath>,
    /// Span of the `before_boot` key, for the framework refusal.
    before_boot_span: Option<Span>,
}

/// What ends this image (RFC-0077's three values, identical on the cmake side).
#[derive(Copy, Clone, PartialEq, Eq, Default)]
enum PanicPolicy {
    /// Route to `nros_platform_panic` — the board's honest ending.
    ///
    /// M5 made this the DEFAULT (was `Own` through M1-M4, which kept every step
    /// behaviour-identical while the images migrated). An entry that says
    /// nothing about panics now gets a working ending, which is the ergonomic
    /// goal of the whole surface.
    ///
    /// Safe to flip only because M2/M3 migrated every image and M6 enforces it:
    /// at the time of the flip, ZERO embedded images called `main!()` without an
    /// explicit policy — the staticlib-shaped ones are derived (the lib owns the
    /// item) and hosted ones are excluded by the `cfg` below.
    #[default]
    Platform,
    /// Park the core, for images that must not print.
    Halt,
    /// This image supplies its own provider; emit nothing.
    ///
    /// A POSITIVE declaration, not an absence: an image bringing
    /// `esp-backtrace` or `panic-semihosting` states it, so the build can tell
    /// "deliberate" from "forgot".
    Own,
}

impl Parse for MainArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut out = MainArgs::default();
        if input.is_empty() {
            return Ok(out);
        }
        // Parse `key = value` pairs, comma-separated. Allow a trailing
        // comma — matches every other Rust attribute-arg syntax.
        let pairs: Punctuated<KeyValue, Token![,]> = Punctuated::parse_terminated(input)?;
        for KeyValue { key, value } in pairs {
            let key_name = key.to_string();
            match key_name.as_str() {
                // phase-484 W8c — Form 2 is RETIRED (deprecated in W4g, shipped
                // in release 0.5.0-nros2). An explicit board path skipped the
                // leaf's `system.toml` and hard-wired `OwnedSpin`, so it dropped
                // the board's framework; an out-of-tree board now states its
                // type in its own manifest and reaches Form 1.
                "board" => {
                    let _ = value;
                    return Err(syn::Error::new(key.span(), RETIRED_BOARD_ARG));
                }
                "launch" => {
                    let s = match value {
                        KvValue::Str(s) => s,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`launch = ` takes a string literal",
                            ));
                        }
                    };
                    out.launch = Some(s);
                }
                "model" => {
                    let s = match value {
                        KvValue::Str(s) => s,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`model = ` takes a string literal \
                                 (e.g. `\"demo_bringup\"` or \
                                 `\"demo_bringup:config/system_model.yaml\"`)",
                            ));
                        }
                    };
                    out.model = Some(s);
                }
                "host" => {
                    // phase-326 (issue 0364) — the bake-time host filter is
                    // gone with `<node machine=>` (ROS 1 syntax). Fail with
                    // migration guidance rather than the generic unknown-key
                    // error.
                    // phase-326 / issue 0364 removed `host =`.
                    return Err(syn::Error::new(
                        key.span(),
                        "`host = ` was removed — \
                         multi-host partitions at RESOLVE time now. Point \
                         `model = ` at the per-host SystemModel instead \
                         (resolved with `host:=<id>`, e.g. \
                         `model = \"demo_bringup:config/multihost_robot1_model.yaml\"`)",
                    ));
                }
                "args" => {
                    let list = match value {
                        KvValue::Args(pairs) => pairs,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`args = ` takes a list of `(\"key\", \"value\")` tuples",
                            ));
                        }
                    };
                    out.args = list;
                }
                "spin" => {
                    // issue 0274 — only the literal "forever" is accepted;
                    // bounded spins stay on the NROS_ENTRY_SPIN_MS env so
                    // test fixtures keep their per-run control.
                    let lit = match value {
                        KvValue::Str(s) => s,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`spin = ` takes a string literal (`spin = \"forever\"`)",
                            ));
                        }
                    };
                    if lit.value() != "forever" {
                        return Err(syn::Error::new(
                            lit.span(),
                            "`spin = ` accepts only \"forever\" — bounded spins \
                             ride the NROS_ENTRY_SPIN_MS env",
                        ));
                    }
                    out.spin_forever = true;
                }
                "panic" => {
                    // phase-366 W7.a — the value set is closed on purpose. A
                    // free-form string here would be a policy this macro cannot
                    // implement, and the error naming the three is how an image
                    // discovers the surface exists.
                    let lit = match value {
                        KvValue::Str(s) => s,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`panic = ` takes a string literal \
                                 (`panic = \"platform\"`, `\"halt\"` or `\"own\"`)",
                            ));
                        }
                    };
                    out.panic = match lit.value().as_str() {
                        "platform" => PanicPolicy::Platform,
                        "halt" => PanicPolicy::Halt,
                        "own" => PanicPolicy::Own,
                        other => {
                            return Err(syn::Error::new(
                                lit.span(),
                                format!(
                                    "`panic = \"{other}\"` is not a policy \
                                     (expected \"platform\" — route to \
                                     `nros_platform_panic`, \"halt\" — park the \
                                     core, or \"own\" — this image supplies its \
                                     own `#[panic_handler]`)"
                                ),
                            ));
                        }
                    };
                }
                "before_boot" => {
                    let path = match value {
                        KvValue::Path(p) => p,
                        KvValue::Str(s) => {
                            return Err(syn::Error::new(
                                s.span(),
                                "`before_boot = ` takes a function PATH, not a string \
                                 (`before_boot = my_pkg::open_can`)",
                            ));
                        }
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`before_boot = ` takes a function path \
                                 (`before_boot = my_pkg::open_can`)",
                            ));
                        }
                    };
                    out.before_boot = Some(path);
                    out.before_boot_span = Some(key.span());
                }
                "custom_tasks" => {
                    // Phase 216.B.4 — `custom_tasks = [ident, ident,
                    // ...]`. Stored even when empty so the framework-
                    // dispatch error fires regardless of list length.
                    let idents = match value {
                        KvValue::IdentList(v) => v,
                        _ => {
                            return Err(syn::Error::new(
                                key.span(),
                                "`custom_tasks = ` takes a list of fn idents, \
                                 e.g. `custom_tasks = [adc_sample, ui_redraw]`",
                            ));
                        }
                    };
                    out.custom_tasks = Some(idents);
                    out.custom_tasks_span = Some(key.span());
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown `nros::main!` argument `{other}` \
                             (expected one of: board, launch, model, args, custom_tasks, spin, panic, before_boot)"
                        ),
                    ));
                }
            }
        }
        if out.launch.is_some() && out.model.is_some() {
            // phase-330 W7 made `launch` the canonical spelling.
            return Err(syn::Error::new(
                Span::call_site(),
                "nros::main!: `launch` and `model` are mutually exclusive — `launch` names \
                 your input (the canonical spelling); `model` names the \
                 resolved artifact directly (expert override, deprecated)",
            ));
        }
        Ok(out)
    }
}

struct KeyValue {
    key: Ident,
    value: KvValue,
}

enum KvValue {
    /// A bare path value: `before_boot = my_pkg::open_can`. The retired
    /// `board = X` (phase-484 W8c) parses here too, so it still gets its own
    /// diagnostic rather than a generic syn error.
    Path(SynPath),
    /// `launch = "demo_bringup:sim.launch.xml"`
    Str(LitStr),
    /// `args = [("use_sim", "true"), ...]`
    Args(Vec<(String, String)>),
    /// Phase 216.B.4 — `custom_tasks = [adc_sample, ui_redraw, ...]`.
    /// Empty list is valid (parses to `vec![]`).
    IdentList(Vec<Ident>),
}

impl Parse for KeyValue {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        // Try the array form first — two shapes share the bracket:
        // `args = [("k","v"), ...]` (tuple-string pairs) and
        // `custom_tasks = [foo, bar]` (bare idents, Phase 216.B.4).
        // Dispatch on the key name so each form's parser sees only
        // its expected token shape (cleaner diagnostics).
        if input.peek(syn::token::Bracket) {
            let content;
            syn::bracketed!(content in input);
            if key == "custom_tasks" {
                // Bare-ident list; empty `[]` parses to `vec![]`.
                let idents: Punctuated<Ident, Token![,]> = Punctuated::parse_terminated(&content)?;
                let collected: Vec<Ident> = idents.into_iter().collect();
                return Ok(KeyValue {
                    key,
                    value: KvValue::IdentList(collected),
                });
            }
            let pairs: Punctuated<TupleStrPair, Token![,]> =
                Punctuated::parse_terminated(&content)?;
            let collected = pairs
                .into_iter()
                .map(|p| (p.k.value(), p.v.value()))
                .collect();
            return Ok(KeyValue {
                key,
                value: KvValue::Args(collected),
            });
        }
        // A bare string literal -> KvValue::Str. Anything else -> Path.
        if input.peek(LitStr) {
            let s: LitStr = input.parse()?;
            return Ok(KeyValue {
                key,
                value: KvValue::Str(s),
            });
        }
        let path: SynPath = input.parse()?;
        Ok(KeyValue {
            key,
            value: KvValue::Path(path),
        })
    }
}

struct TupleStrPair {
    k: LitStr,
    v: LitStr,
}

impl Parse for TupleStrPair {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let content;
        syn::parenthesized!(content in input);
        let k: LitStr = content.parse()?;
        content.parse::<Token![,]>()?;
        let v: LitStr = content.parse()?;
        Ok(TupleStrPair { k, v })
    }
}

/// The cargo-provided variable `key` of the crate being expanded
/// (`CARGO_MANIFEST_DIR`, `CARGO_PKG_NAME`).
///
/// Issue 1766 — one reader, so a unit test can expand the macro over a
/// throwaway leaf through a per-thread override instead of mutating the
/// process environment (which needs `unsafe` and races every other test).
/// A single-package leaf's deployment, for the image being built.
///
/// Issue 1305 — a cargo leaf may declare several images (one per RMW and ROS
/// edition); the image's generated settings file names the one it builds in
/// [`IMAGE_ENV`](nros_orchestration_ir::leaf_system::IMAGE_ENV), so the locator,
/// RMW overlay and board this expansion bakes are THAT image's. Unset (a plain
/// `cargo build` with no settings file, the host metadata probe), the leaf's
/// own rule applies: one image, or `[system] default_images`.
fn read_leaf_image(
    manifest_dir: &std::path::Path,
) -> Result<Option<nros_orchestration_ir::leaf_system::LeafSystem>, String> {
    match entry_env(nros_orchestration_ir::leaf_system::IMAGE_ENV)
        .and_then(|v| v.into_string().ok())
        .filter(|v| !v.trim().is_empty())
    {
        // `read_image` answers for a bringup too; a macro reading a leaf must
        // only take the image a LEAF declares, so a directory with no package
        // manifest keeps `read`'s `None`.
        Some(id) if nros_orchestration_ir::leaf_system::is_package_dir(manifest_dir) => {
            nros_orchestration_ir::leaf_system::read_image(manifest_dir, id.trim())
        }
        _ => nros_orchestration_ir::leaf_system::read(manifest_dir),
    }
}

/// The `system.toml` the model was RESOLVED against (`meta.inputs`), so
/// per-target system tomls are honoured. Issue 0293 — those paths are recorded
/// RELATIVE to the bringup package; older models carry an absolute one; accept
/// both, absolute first. The bringup's own `system.toml` when none is recorded.
fn model_system_toml(
    model: &ros_launch_manifest_model::SystemModel,
    bringup_dir: &std::path::Path,
) -> std::path::PathBuf {
    model
        .meta
        .inputs
        .iter()
        .filter(|i| {
            std::path::Path::new(&i.path)
                .extension()
                .is_some_and(|e| e == "toml")
        })
        .find_map(|i| {
            let raw = std::path::Path::new(&i.path);
            let candidate = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                bringup_dir.join(raw)
            };
            candidate.exists().then_some(candidate)
        })
        .unwrap_or_else(|| bringup_dir.join("system.toml"))
}

// GitHub #6791.
/// The kernel tick, µs, of the timing profile the image being built selects
/// in `system_toml` (`[timing.select]`, held to the image's `board`), the one
/// the C/C++ roads read through the same
/// [`SystemTiming::profile_for_image`](nros_orchestration_ir::timing_profile::SystemTiming::profile_for_image).
/// `Ok(None)` when no image is named (`leaf_system::IMAGE_ENV`), the file has no
/// `[timing]`, or the image selects no profile or a profile with no tick.
fn image_tick_us(system_toml: &std::path::Path) -> Result<Option<u64>, String> {
    let Some(image) = entry_env(nros_orchestration_ir::leaf_system::IMAGE_ENV)
        .and_then(|v| v.into_string().ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    let Ok(raw) = nros_system_include::read_to_string(system_toml) else {
        return Ok(None);
    };
    let doc: toml::Table = raw
        .parse()
        .map_err(|e| format!("{}: {e}", system_toml.display()))?;
    let Some(timing) = doc.get("timing").cloned() else {
        return Ok(None);
    };
    let timing: nros_orchestration_ir::timing_profile::SystemTiming = timing
        .try_into()
        .map_err(|e| format!("{}: [timing]: {e}", system_toml.display()))?;
    let board = doc
        .get("image")
        .and_then(|t| t.get(&image))
        .and_then(|t| t.get("board"))
        .and_then(toml::Value::as_str)
        .unwrap_or_default();
    Ok(timing
        .profile_for_image(&image, board)
        .map_err(|e| e.to_string())?
        .and_then(|p| p.tick_us))
}

fn entry_env(key: &str) -> Option<std::ffi::OsString> {
    #[cfg(test)]
    if let Some(v) = ENTRY_ENV_OVERRIDE.with(|m| m.borrow().get(key).cloned()) {
        return Some(v.into());
    }
    std::env::var_os(key)
}

#[cfg(test)]
thread_local! {
    /// Per-thread `entry_env` overrides for the unit tests (issue 1766).
    static ENTRY_ENV_OVERRIDE: std::cell::RefCell<BTreeMap<String, String>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// Issue 1766 — serialises the tests that set `NROS_BOARD_FRAMEWORK`, a
/// process environment variable `build_main` reads, against the tests that
/// expand the macro. Test threads share one environment.
#[cfg(test)]
static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Entry point — emits the `fn main()` body. Errors surface as
/// `compile_error!()` spans pointing at the macro invocation.
pub fn expand(input: TokenStream) -> TokenStream {
    let args = parse_macro_input!(input as MainArgs);
    match build_main(args) {
        Ok(ts) => ts.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

/// Errors carry a span — when we have a relevant token, attach it; when
/// the failure is environmental (Cargo.toml missing, launch parse
/// failed), fall back to `Span::call_site()`.
type MacroResult<T> = std::result::Result<T, syn::Error>;

fn build_main(mut args: MainArgs) -> MacroResult<proc_macro2::TokenStream> {
    // CARGO_MANIFEST_DIR is set by cargo when compiling proc-macro
    // consumers; if missing we fail loud — proc-macros without a
    // manifest dir would have no way to find Cargo.toml or workspace
    // root.
    let manifest_dir = entry_env("CARGO_MANIFEST_DIR").ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            "nros::main!: CARGO_MANIFEST_DIR not set (cargo must drive the build)",
        )
    })?;
    let manifest_dir = PathBuf::from(manifest_dir);

    // List of files that participated in the macro's decision so we
    // can emit `include_bytes!` rebuild stamps below. Always
    // canonicalised so the paths survive cargo's relocation tricks.
    let mut tracked: Vec<PathBuf> = Vec::new();
    // Issue 1537 - set when the expansion read `$DOTCONFIG`, so the emitted
    // code names it through `option_env!` and rustc records it as an
    // `env-dep` of this crate: cargo then rebuilds when the variable CHANGES
    // (a different image, or none), not only when the file it names does.
    let mut track_dotconfig_env = false;

    // phase-445 W5 — the bringup this entry boots. A workspace entry states no
    // deployment of its own; the bringup's `[image.<id>]` that claims it does
    // (`leaf_system::for_entry`), so the board resolution below needs to know
    // which bringup that is. Taken from `launch =` here, or from the
    // deprecated `model =` just below.
    let mut entry_bringup: Option<PathBuf> = None;
    // True when the macro derived `model` from `launch = …` itself, so it may
    // re-pick the per-target model once the board is known.
    let mut launch_addressed = false;

    // --- phase-330 W7: `launch = "<bringup>[:<file.launch.xml>]"` is the
    // INPUT-ADDRESSED spelling — the user names their launch file, never the
    // model artifact. Normalize it here into the `model =` flow: map
    // (launch, args) to the model's bringup-relative path via the ONE shared
    // rule (`nros_orchestration_ir::model_location::launch_to_model_rel` —
    // [[model]] declarations for arg-bound variants, derive rule otherwise)
    // and let the existing model arm resolve/consume it (build dir first,
    // committed fallback until W4.a). This is NOT the phase-296-deleted parse
    // path: no launch XML is parsed here — the launch file only ADDRESSES the
    // resolver output the build layer produced.
    if let Some(launch_lit) = args.launch.take() {
        let launch_value = launch_lit.value();
        let (bringup_name, launch_file) = match launch_value.split_once(':') {
            Some((b, f)) => (b.trim().to_string(), Some(f.trim().to_string())),
            None => (launch_value.trim().to_string(), None),
        };
        if bringup_name.is_empty() {
            return Err(syn::Error::new(
                launch_lit.span(),
                "nros::main!: empty bringup pkg name in `launch = \"...\"`",
            ));
        }
        let workspace_root = nros_pkg_index::detect_workspace_root(&manifest_dir).map_err(|e| {
            syn::Error::new(
                launch_lit.span(),
                format!("nros::main!: detect_workspace_root: {e}"),
            )
        })?;
        let pkg_index = nros_pkg_index::build_pkg_index(&workspace_root).map_err(|e| {
            syn::Error::new(
                launch_lit.span(),
                format!("nros::main!: build_pkg_index: {e}"),
            )
        })?;
        let bringup_dir = pkg_index
            .resolve_pkg(&bringup_name)
            .map_err(|e| syn::Error::new(launch_lit.span(), format!("nros::main!: {e}")))?;
        // Rebuild when the USER'S inputs change: the launch file and
        // system.toml are what the mapping (and the resolver behind it) read.
        if let Some(f) = &launch_file {
            tracked.push(bringup_dir.join("launch").join(f));
        }
        tracked.push(bringup_dir.join("system.toml"));
        entry_bringup = Some(bringup_dir.to_path_buf());
        launch_addressed = true;
        let launch_args: Vec<(String, String)> = args.args.clone();
        let model_rel = nros_orchestration_ir::model_location::launch_to_model_rel(
            bringup_dir,
            launch_file.as_deref(),
            &launch_args,
        )
        .map_err(|e| syn::Error::new(launch_lit.span(), format!("nros::main!: {e}")))?;
        args.model = Some(LitStr::new(
            &format!("{bringup_name}:{model_rel}"),
            launch_lit.span(),
        ));
    }

    // --- Board resolution ---
    // `deploy` is `Some(...)` only when the macro had to read the
    // Entry pkg's `[package.metadata.nros.entry] deploy = "..."` key
    // (form 1). Since phase-484 W8c retired `board = X` this is every
    // entry; RTIC is the image's own `framework = "rtic"`.
    //
    // phase-445 W3 (RFC-0098 D3/D5) — the board, RMW and network identity come
    // from the ONE leaf reader, `nros_orchestration_ir::leaf_system`: the leaf's
    // `system.toml` (`[image.<id>] board`), else the retiring
    // `[package.metadata.nros.{entry,deploy.*}]` keys. This macro used to walk
    // those manifest tables itself, in three places.
    let (board_path, deploy_for_framework, leaf_decl): (
        SynPath,
        Option<String>,
        Option<nros_orchestration_ir::leaf_system::LeafSystem>,
    ) = {
        tracked.push(manifest_dir.join("Cargo.toml"));
        // The deprecated `model = "<bringup>[:file]"` names the bringup too;
        // resolve it here so an entry spelled that way finds its image.
        if entry_bringup.is_none()
            && let Some(model_lit) = &args.model
        {
            let name = model_lit
                .value()
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            if !name.is_empty() {
                entry_bringup = nros_pkg_index::detect_workspace_root(&manifest_dir)
                    .ok()
                    .and_then(|ws| nros_pkg_index::build_pkg_index(&ws).ok())
                    .and_then(|idx| idx.resolve_pkg(&name).ok().map(|p| p.to_path_buf()));
            }
        }
        // A leaf's own `system.toml`, else the bringup image that claims
        // this entry (phase-445 W5) — keyed on the PACKAGE name cargo is
        // compiling, which is `<id>_entry` for a generated entry.
        let entry_pkg = entry_env("CARGO_PKG_NAME")
            .and_then(|v| v.into_string().ok())
            .unwrap_or_default();
        let leaf = match &entry_bringup {
            Some(b) => nros_orchestration_ir::leaf_system::for_entry(&manifest_dir, &entry_pkg, b),
            None => read_leaf_image(&manifest_dir),
        }
        .map_err(|e| syn::Error::new(Span::call_site(), format!("nros::main!: {e}")))?;
        if let Some(l) = &leaf {
            tracked.push(l.origin_path().to_path_buf());
        }
        // RFC-0098 D3 -- the leaf's system.toml names its board.
        let declared = leaf.as_ref().and_then(|l| l.board.clone()).ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                format!(
                    "nros::main!: `{}` declares no board.\n  Hint: write `{}` with \
                     `[image.<id>] board = \"<board>\"` (e.g. `\"linux\"`, \
                     `\"freertos\"`, `\"zephyr\"`) — or, for an entry in \
                     a workspace, give the bringup an image that builds it \
                     (`entry = \"{entry_pkg}\"`).",
                    manifest_dir.display(),
                    manifest_dir
                        .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                        .display()
                ),
            )
        })?;
        // The board AS DECLARED, and nothing else. An earlier cut of W5 fell
        // back to the image id when the declared board was not a table key
        // (for a Zephyr image whose `board` spells the framework's name) —
        // which also made a TYPO build for whatever board the image id
        // names: `[image.linux] board = "frobnicator"` compiled as native,
        // the declared value unable to take effect and nothing saying so
        // (`unknown_board_emits_compile_error`). The table is the one
        // answer, as it was before W5 — and a framework spelling such as
        // `native_sim/native/64` is not in it, because an image never
        // authors one (issue 1519: `nros build` refuses it, naming the
        // nano-ros id, `zephyr`).
        let deploy = declared;
        // A launch-addressed entry reads the model `nros sync` resolved for
        // its board's scheduling target, when its launch serves images on
        // several targets (one model per target then).
        if launch_addressed
            && let (Some(bringup), Some(model_lit)) = (&entry_bringup, &args.model)
            && let Some((name, rel)) = model_lit.value().split_once(':')
        {
            let target = nros_entry_lower::sched_task_rtos_key_for(&deploy);
            let picked = nros_orchestration_ir::model_location::select_target_model(
                bringup,
                rel,
                Some(target),
            );
            if picked != rel {
                args.model = Some(LitStr::new(&format!("{name}:{picked}"), model_lit.span()));
            }
        }
        // phase-484 W4g — the in-tree table first; then the board crate's
        // own `[package.metadata.nros.board] type`, which the Entry
        // package's build script hands over as `NROS_BOARD_TYPE`
        // (`nros_build::emit_board_framework`). That is the Form-1 route
        // for an out-of-tree board, which used to need `board = X`.
        //
        // RFC-0135 D2 -- the board's type comes FIRST: `nros build` reads
        // the definition's `[board.entry] type` and puts it in the entry's
        // cargo settings, which is the only way a board package
        // outside nano-ros can be named. The compiled-in table stays as the
        // fallback until every in-tree board crate states its type.
        let resolved = entry_env("NROS_BOARD_TYPE")
            .and_then(|v| v.into_string().ok())
            .filter(|v| !v.trim().is_empty())
            .and_then(|v| syn::parse_str::<SynPath>(v.trim()).ok())
            .or_else(|| board_path_for(&deploy));
        let resolved = resolved.ok_or_else(|| {
            // phase-500 W1 — a retired key gets its replacement, not a list.
            if let Some(hint) = nros_entry_lower::retired_board_key_hint(&deploy) {
                return syn::Error::new(Span::call_site(), format!("nros::main!: {hint}"));
            }
            syn::Error::new(
                Span::call_site(),
                format!(
                    "nros::main!: unknown board `{deploy}` (from `{}`). \
                     Known boards: {}.\n  For a board of your own, state its type in \
                     the board's `nros-board.toml`, `[board.entry] type = \
                     \"::my_board::MyBoard\"`, and build with `nros build`, which hands \
                     it to this macro. A plain cargo build takes it from the board \
                     crate's `[package.metadata.nros.board] type` through \
                     `nros_build::emit_board_framework()` in this package's build.rs.",
                    leaf.as_ref()
                        .map(|l| l.origin_path().display().to_string())
                        .unwrap_or_default(),
                    known_boards_csv()
                ),
            )
        })?;
        (resolved, Some(deploy), leaf)
    };
    // RFC-0111 D2/D3 (phase-562 W3) — the image's board descriptor (the file
    // the CLI resolved its board to), for its `frameworks` and `entry_types`.
    let board_descriptor = match deploy_for_framework.as_deref() {
        Some(d) => read_board_descriptor(d, &mut tracked)
            .map_err(|e| syn::Error::new(Span::call_site(), e))?,
        None => None,
    };
    // Issue 3049 — the board's RTOS family, from its descriptor's `platform`
    // (in-tree and out-of-tree alike), else from the in-tree key table.
    let board_family = board_family_of(deploy_for_framework.as_deref(), board_descriptor.as_ref());
    // RFC-0111 D3 (phase-562 W2) — the image's own `framework`, resolved
    // against the board through `nros_orchestration_ir::image_framework`.
    let framework = match deploy_for_framework.as_deref() {
        Some(d) => try_framework_for(
            d,
            leaf_decl.as_ref().and_then(|l| l.framework.as_deref()),
            board_descriptor.as_ref(),
        )
        .map_err(|e| syn::Error::new(Span::call_site(), e))?,
        None => Framework::OwnedSpin,
    };
    // GitHub #7640 — the entry shape the IMAGE chose (`[image.<id>]
    // entry_shape`), checked against the framework and the board's descriptor
    // through the one resolver. `start-stop` replaces the `main` with the
    // `nros_app_start` / `nros_app_stop` exports below.
    let declared_entry_shape = leaf_decl.as_ref().and_then(|l| l.entry_shape.as_deref());
    let start_stop = match deploy_for_framework.as_deref() {
        Some(d) => {
            let shapes = board_descriptor
                .as_ref()
                .map(nros_orchestration_ir::DescriptorBoot::entry_shape_list);
            nros_orchestration_ir::image_entry_shape(
                declared_entry_shape,
                framework_name(framework).unwrap_or("zephyr"),
                shapes.as_deref(),
            )
            .map_err(|e| {
                syn::Error::new(Span::call_site(), format!("nros::main!: board `{d}`: {e}"))
            })? == Some("start-stop")
        }
        None => false,
    };
    if start_stop && !package_emits_staticlib(&manifest_dir.join("Cargo.toml")) {
        return Err(syn::Error::new(
            Span::call_site(),
            "nros::main!: `entry_shape = \"start-stop\"` exports `nros_app_start` / \
             `nros_app_stop` for a host process to link, and emits no `main`: this package \
             must build a staticlib (`[lib] crate-type = [\"staticlib\"]`, the macro in \
             `lib.rs`).",
        ));
    }
    // RFC-0111 D3 (phase-562 W3) — the board TYPE follows the framework: a
    // board that boots two frameworks with two types names the type per
    // framework in its descriptor's `entry_types`. The canonical path also keys
    // the RTIC board spec.
    let board_type: Option<String> =
        match (deploy_for_framework.as_deref(), framework_name(framework)) {
            (Some(d), Some(fw)) => nros_orchestration_ir::board_type_for(
                d,
                fw,
                &board_descriptor
                    .as_ref()
                    .map(|b| b.entry_types.clone())
                    .unwrap_or_default(),
            ),
            _ => None,
        };
    let board_path = match &board_type {
        Some(ty) => syn::parse_str::<SynPath>(ty).map_err(|e| {
            syn::Error::new(
                Span::call_site(),
                format!("nros::main!: board type `{ty}` (the descriptor's `entry_types`): {e}"),
            )
        })?,
        None => board_path,
    };
    // The board crate's root path (`::nros_board_x`),
    // for items the entry reaches through the board's own re-exports.
    let board_crate_root: proc_macro2::TokenStream = {
        let mut p = board_path.clone();
        p.segments.pop();
        p.segments.pop_punct();
        quote! { #p }
    };
    // Issue 1381 — does an entry for this board link `std`? A `#![no_std]`
    // entry has no `std` in its crate root on ANY target, so the OwnedSpin
    // hosted scaffold (which needs `std::env` / `std::time` / `std::process`)
    // cannot merely be `#[cfg]`-gated away from `target_os = "none"`: a bare
    // `cargo build` in a bare-metal leaf that names no `--target` compiles the
    // hosted arm for the host and fails with two `cannot find std in the crate
    // root`s pointing at the macro call. Unknown board (an out-of-tree board
    // reaching us through `NROS_BOARD_FRAMEWORK`, or an explicit `board =`
    // override with no deploy key) ⇒ assume hosted, which is what this emitted
    // before the column existed.
    let entry_links_std: bool = deploy_for_framework
        .as_deref()
        .and_then(nros_orchestration_ir::board_entry_links_std)
        .unwrap_or(true);

    // Phase 216.B.4 — `custom_tasks = [...]` only applies to the
    // RTIC emit. OwnedSpin has no `mod __nros_app { ... }`
    // body for the macro to splice into, so flag misuse early with a
    // span pointing at the key.
    if args.custom_tasks.is_some() && framework != Framework::Rtic {
        let span = args.custom_tasks_span.unwrap_or_else(Span::call_site);
        let framework_label = match framework {
            Framework::OwnedSpin => "OwnedSpin",
            Framework::Zephyr => "Zephyr",
            Framework::Rtic => unreachable!(),
        };
        return Err(syn::Error::new(
            span,
            format!(
                "nros::main!: `custom_tasks = [...]` is only valid for the RTIC framework \
                 (current framework: {framework_label}). \
                 RTIC splices each ident as a `#[task]` inside the generated `mod __nros_app` \
                 body; other frameworks have no equivalent splice point."
            ),
        ));
    }

    // RFC-0065 D5 amendment — `before_boot` has a splice point only where the
    // macro writes the first statement of the boot: the OwnedSpin, Zephyr and
    // esp-hal entry bodies. RTIC's `#[init]` belongs to the framework, which
    // has its own init hook for exactly this.
    if args.before_boot.is_some() && framework == Framework::Rtic {
        let span = args.before_boot_span.unwrap_or_else(Span::call_site);
        let label = "RTIC";
        return Err(syn::Error::new(
            span,
            format!(
                "nros::main!: `before_boot` is not available on the {label} framework, \
                 whose own init owns the first statement. Put the step in the board's \
                 `init_hardware`, or in the framework's init."
            ),
        ));
    }
    // The hook's call, typed through a binding so a wrong signature is reported
    // as a mismatch against the documented one rather than deep in the body.
    let before_boot_call: proc_macro2::TokenStream = match &args.before_boot {
        Some(path) => quote! {
            {
                let __nros_before_boot: fn() -> ::core::result::Result<(), &'static str> = #path;
                __nros_before_boot().map_err(
                    ::nros::__macro_support::nros_platform::RuntimeError::BeforeBoot,
                )?;
            }
        },
        None => quote! {},
    };

    // --- Phase 228.G — per-sched-task resolution state (RFC-0032 §6) ---
    // Populated only in the launch arm (where bringup_dir + node pkgs are in
    // scope). `node_groups` maps a node *instance* name → its declared callback
    // groups; `node_instances` is every launch node name (for the
    // instance-identity check vs `[[component]]`). `resolved_sched_tasks` stays `None`
    // unless `system.toml` declares `[tasks.*]`.
    let mut node_groups: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
    // issue 1172 — bare name -> namespace, for the sched task filter's node key. Built
    // from the SAME FQN split that makes each node's `NodeIdentity`, so the
    // filter names a node exactly as the node is created.
    let mut node_namespaces: BTreeMap<String, String> = BTreeMap::new();
    let mut node_instances: Vec<String> = Vec::new();
    // issue 1676 — the contract-monitor rows of the nodes this entry deploys
    // (empty for an uncontracted model and for the self-bringup arm).
    let mut contract_rows: (
        Vec<nros_orchestration_ir::contract_monitors::MonitorRow>,
        Vec<nros_orchestration_ir::contract_monitors::AgeRow>,
    ) = (Vec::new(), Vec::new());
    // phase-462 W4 -- each contract mode's variant of the rows above, in mode-id
    // order and sliced the same way (empty for a model with no modes).
    let mut mode_rows: Vec<(
        String,
        Vec<nros_orchestration_ir::contract_monitors::MonitorRow>,
        Vec<nros_orchestration_ir::contract_monitors::AgeRow>,
    )> = Vec::new();
    // phase-462 W3b -- kept only when the model declares hazards, which the
    // monitor-table emitter lowers onto the rows above.
    let mut hazard_model: Option<ros_launch_manifest_model::SystemModel> = None;
    // GitHub #7325 -- the topics this entry's nodes receive as E2E companion
    // frames, from the contract's Data ID and the platform file's carrier.
    let mut companion_rows: Vec<nros_orchestration_ir::e2e_companion::CompanionRow> = Vec::new();
    // GitHub #7573 -- the deadline-released reactions of the nodes deployed here.
    let mut qos_deadline_rows: Vec<nros_orchestration_ir::qos_deadline::QosDeadlineRuntimeRow> =
        Vec::new();
    // GitHub #7749 -- the miss windows of the weakly-hard callbacks deployed here.
    let mut miss_window_rows: Vec<nros_orchestration_ir::miss_window::MissWindowRow> = Vec::new();
    // phase-462 W4c -- each mode's derived sched task deadlines and switch budget.
    let mut mode_sched_task =
        nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines::default();
    let mut mode_switch: Vec<(u32, String)> = Vec::new();
    let mut resolved_sched_tasks: Option<ResolvedSchedTaskTable> = None;
    // issue 0438 — the sched task names the SYSTEM declared, as opposed to the ones
    // that survived membership resolution. Empty when the schedule is derived.
    let mut authored_sched_task_names: Vec<String> = Vec::new();
    // Phase 264 W2 — the self-bringup arm's `lifecycle` axis: its boot autostart
    // (0 none / 1 configure / 2 active), applied to every node whose own code
    // registered a lifecycle machine (RFC-0128 D2, ruled 2026-11-13).
    let mut lifecycle_code: Option<u8> = None;
    // RFC-0128 D2 (phase-554 W2) — the launch arm's managed nodes: per entry of
    // `lowered_nodes`, that node's own boot autostart when the model marks it
    // managed, else `None`. Each managed node gets its own machine, registered
    // right after its `register` call; none is registered on the executor's
    // identity.
    let mut node_lifecycle: Vec<Option<u8>> = Vec::new();
    // Phase 264 W4b — the `param_services` capability (launch arm: the overlay) →
    // register the ROS 2 param services + seed the volatile store from the baked params.
    let mut param_services_enabled = false;
    // phase-461 W6 — the `params` axis without `param_services`: build the
    // store before the nodes register, serve nothing.
    let mut param_store_enabled = false;
    // Issue 1766 follow-up — on the LAUNCH arm, the const-asserts for every
    // capability axis the model's `execution.features` declares, except the two
    // whose wiring calls assert their own feature (`param_services_call`,
    // `lifecycle_call_tokens`). The Form-1 arm's twin is `leaf_axis_asserts`.
    let mut launch_axis_asserts = proc_macro2::TokenStream::new();
    // phase-267 W1c/C4 — when `system.toml` declares a `[[bridge]]` AND `nros sync`
    // has generated `<bringup>/nros-bridge.toml`, the entry is a cross-RMW bridge:
    // the macro emits a `run_from_config_str(include_str!(<that file>))` main
    // instead of the ordinary register/spin entry. Holds the absolute path.
    let mut bridge_config_path: Option<PathBuf> = None;
    // Issue 0106 — the RMW backends a `[[bridge]]` Entry uses, read from
    // `system.toml` (resolved via `[[bridge]]` endpoints + `[[domain]]` rmws).
    // The macro emits `nros_rmw_<x>::register()` for each so the linker doesn't
    // dead-strip the backend's self-register `.init_array` ctor (the data-driven
    // `run_from_config` path references no backend symbol on its own).
    let mut bridge_rmws: Vec<String> = Vec::new();
    // phase-432 W2.4 — the per-node runtime bake, ONE struct per node.
    //
    // This was FOUR parallel vectors — ~~`node_param_bakes`~~ (phase-264 W4a),
    // ~~`node_qos_bakes`~~ (issue 0052), ~~`node_identity_bakes`~~ (phase-268 W1),
    // ~~`node_remap_bakes`~~ (phase-305 W3 / issue 0255) — each indexed
    // positionally against `pkg_idents` and each pushed from a different arm.
    // Two failure modes went with that shape: an arm that pushes to three of
    // four silently shifts every later node's identity, and a fifth feature
    // arriving as a fifth vector is exactly how the CLI's Rust renderer fell
    // four features behind the macro (archived issue 0302).
    //
    // `LoweredNode` also makes the facts SHAREABLE: `nros codegen entry`'s
    // Rust renderer builds the same type from its own `Plan`, and the parity
    // corpus at `packages/tooling/nros-entry-lower/testdata/parity/` is rendered
    // by both and compared (see `entry_parity` below). Empty in the
    // self-bringup arm, where the node has no launch facts at all.
    let mut lowered_nodes: Vec<LoweredNode> = Vec::new();
    // phase-446 W6 -- the parameters the deployed nodes' contracts declare.
    // Empty in the self-bringup arm (no model) and for a model whose contract
    // declares none: then nothing is checked, as before.
    let mut declared_nodes: Vec<nros_orchestration_ir::declared_params::DeclaredNodeParams> =
        Vec::new();
    // Issue 0257 — callback-slot-consuming entities the model declares for the
    // nodes THIS entry deploys (subs + service servers/clients + action
    // servers/clients). A LOWER bound: the model has no timer/guard-condition
    // entity. `0` in the self-bringup arm (no model) and for a model whose
    // launch tree carried no wiring — both keep the pre-0257 emit exactly.
    let mut model_callbacks: usize = 0;

    // --- Launch resolution → list of <pkg_ident> register calls ---
    let pkg_idents: Vec<Ident> = if let Some(model_lit) = &args.model {
        // RFC-0052 / phase-296 R2 — the CANONICAL arm: bake from a
        // resolved SystemModel committed in the bringup pkg. The
        // model's execution layer already carries the resolved sched tasks +
        // bindings + params, so this arm never touches launch XML or
        // system.toml (the sched task resolution reuses the SAME
        // nros-orchestration-ir path the CLI's codegen-system --model does).
        let workspace_root = nros_pkg_index::detect_workspace_root(&manifest_dir).map_err(|e| {
            syn::Error::new(
                model_lit.span(),
                format!("nros::main!: detect_workspace_root: {e}"),
            )
        })?;
        let pkg_index = nros_pkg_index::build_pkg_index(&workspace_root).map_err(|e| {
            syn::Error::new(
                model_lit.span(),
                format!("nros::main!: build_pkg_index: {e}"),
            )
        })?;
        for (_, pkg_dir) in pkg_index.pkgs() {
            tracked.push(pkg_dir.join("package.xml"));
        }

        // `"bringup[:relative/model.yaml]"` (default `config/system_model.yaml`).
        let model_value = model_lit.value();
        let (bringup_name, file_override) = match model_value.split_once(':') {
            Some((b, f)) => (b.trim().to_string(), Some(f.trim().to_string())),
            None => (model_value.trim().to_string(), None),
        };
        if bringup_name.is_empty() {
            return Err(syn::Error::new(
                model_lit.span(),
                "nros::main!: empty bringup pkg name in `model = \"...\"`",
            ));
        }
        let bringup_dir = pkg_index
            .resolve_pkg(&bringup_name)
            .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
        let model_rel = file_override.unwrap_or_else(|| "config/system_model.yaml".to_string());
        // The model is a BUILD ARTIFACT (phase-330), so this asks for it by its
        // inputs: `ensure_model` returns a build-produced copy when one exists
        // (cmake / nros-build resolve into `$NROS_MODEL_DIR` or `$OUT_DIR`
        // before invoking cargo) and otherwise RESOLVES it from the bringup's
        // `system.toml` + launch file.
        //
        // Looking only for the artifact was the gap issue 0414 recorded: a
        // plain `cargo build` of an entry crate runs no build system, so the
        // macro failed with "SystemModel not found" for a model it had every
        // input needed to produce. Entry crates deliberately carry no
        // `build.rs`, which also means no `$OUT_DIR` — there is no build-chosen
        // home to fall back to, so `ensure_model` picks one.
        //
        // `inputs` are the files the model DERIVES from. Tracking them (not
        // just the artifact) is what makes editing `system.toml` or the launch
        // XML rebuild the entry.
        let (model_path, inputs) =
            nros_orchestration_ir::model_location::ensure_model(bringup_dir, &model_rel)
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
        tracked.extend(inputs);
        let yaml = std::fs::read_to_string(&model_path).map_err(|e| {
            syn::Error::new(
                model_lit.span(),
                format!("nros::main!: read `{}`: {e}", model_path.display()),
            )
        })?;
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml).map_err(|e| {
            syn::Error::new(
                model_lit.span(),
                format!(
                    "nros::main!: parse SystemModel `{}`: {e}",
                    model_path.display()
                ),
            )
        })?;
        // phase-486 W3 -- the nano-ros switches and lifecycle default travel
        // beside the model, in the overlay `nros sync` / `ensure_model` wrote.
        //
        // Issue 2700 -- read for the image this build is (`NROS_IMAGE`, which
        // `nros build` states for a workspace entry and a leaf alike), so the
        // services this expansion registers are the ones the image's cargo
        // features and its sizing descriptor were derived for.
        let image = entry_env(nros_orchestration_ir::leaf_system::IMAGE_ENV)
            .and_then(|v| v.into_string().ok())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let model = nros_orchestration_ir::overlay::LoadedModel::with_overlay_beside(
            model,
            &model_path,
            image.as_deref(),
        )
        .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;

        // Bridge entry (phase-267 / R-code.1): the model's `execution.bridges`
        // is the SSoT for "this bringup relays between two RMW sessions". When
        // non-empty AND `nros sync` generated the runtime config
        // (`<bringup>/nros-bridge.toml`), emit the data-driven bridge runner
        // instead of a plain entry, and force-register each bridged RMW
        // backend (issue 0106 anti-dead-strip). Endpoint syntax is
        // `<rmw>:<domain-name>` — the rmw prefix is what we need here.
        if !model.execution.bridges.is_empty() {
            // Issue 2062 — this image's own configuration when it overrides a
            // bridged domain's RMW file (`nros-bridge.<image>.toml`), else the
            // bringup's. Both are `nros sync`'s, keyed by the image the build
            // names (`NROS_IMAGE`); a per-image file appears or goes only when
            // `system.toml` changes, which is tracked.
            let bringup_cfg =
                bringup_dir.join(nros_orchestration_ir::session_properties::BRIDGE_CONFIG);
            let cfg = entry_env(nros_orchestration_ir::leaf_system::IMAGE_ENV)
                .and_then(|v| v.into_string().ok())
                .map(|id| {
                    bringup_dir
                        .join(nros_orchestration_ir::session_properties::bridge_config_for(&id))
                })
                .filter(|p| p.exists())
                .unwrap_or(bringup_cfg);
            if cfg.exists() {
                tracked.push(cfg.clone());
                bridge_config_path = Some(cfg);
                let mut rmws: Vec<String> = model
                    .execution
                    .bridges
                    .iter()
                    .flat_map(|b| [b.from.as_str(), b.to.as_str()])
                    .map(|ep| ep.split(':').next().unwrap_or(ep).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                rmws.sort();
                rmws.dedup();
                bridge_rmws = rmws;
            }
        }

        // phase-562 W10 -- an RTIC image's levels are RTIC software tasks, so it
        // has a sched-task key of its own whatever RTOS family its board has.
        // GitHub #6996 -- one rule, shared with the CLI's entry plan.
        let rtos = nros_entry_lower::image_sched_task_key(
            framework_name(framework),
            &derive_target_rtos(deploy_for_framework.as_deref(), board_family),
        )
        .to_string();
        let board_key = deploy_for_framework.as_deref().unwrap_or("linux");

        // Slice: keep the nodes this Entry's board deploys. No deploy layer =
        // every node (single-image default).
        // (The bake-time host filter is gone — phase-326 / issue 0364:
        // multi-host partitions at RESOLVE time, so a per-host model already
        // contains only that host's nodes.)
        // phase-486 W3 -- PLACEMENT only: the same rule as the CLI's
        // `plan_from_model`, from the same function. The board half
        // (`Deploy.target` / ~~`Mcu`~~ / `extra.kind`) is gone with its only
        // producer, `[deploy.<n>] board`.
        let keep = |fqn: &str| nros_orchestration_ir::overlay::placed_here(&model, fqn);

        // phase-446 W6 -- the same nodes the loop below keeps.
        declared_nodes =
            nros_orchestration_ir::declared_params::declared_params(&model, |f| keep(f));

        // RFC-0128 D2/D6 — the managed nodes and each one's own autostart.
        let managed = model.managed_nodes();

        // Walk nodes in launch declaration order (the model's map preserves it,
        // and the CLI walks the same order).
        let mut idents = Vec::new();
        for (fqn, inst) in &model.structure.nodes {
            if !keep(fqn) {
                continue;
            }
            node_lifecycle.push(
                managed
                    .iter()
                    .find(|m| &m.fqn == fqn)
                    .map(nros_orchestration_ir::overlay::ManagedNode::autostart_code),
            );
            let pkg = inst.pkg.clone().ok_or_else(|| {
                syn::Error::new(
                    model_lit.span(),
                    format!("nros::main!: model node `{fqn}` has no `pkg`"),
                )
            })?;
            let node_pkg_dir = pkg_index.resolve_pkg(&pkg).map_err(|e| {
                syn::Error::new(
                    model_lit.span(),
                    format!("nros::main!: node pkg `{pkg}`: {e}"),
                )
            })?;
            tracked.push(node_pkg_dir.join("package.xml"));
            let cargo_toml = node_pkg_dir.join("Cargo.toml");
            if !cargo_toml.exists() {
                return Err(syn::Error::new(
                    model_lit.span(),
                    format!(
                        "nros::main!: node pkg `{pkg}` has no Cargo.toml at `{}`. \
                         C++ Node pkgs are not supported in Rust Entry pkgs.",
                        node_pkg_dir.display()
                    ),
                ));
            }
            idents.push(Ident::new(&pkg_to_crate_ident(&pkg), Span::call_site()));

            // Params (resolved values ride the model — the embedded target has
            // no record.json to read them from).
            // #276 — `params_files` YAML projects under the inline values.
            // `launch_param_text` (over rlm's `to_bake_string`) is the shared rendering (issue-0269-adjacent:
            // `1.0f64.to_string()` is "1", which the runtime's
            // launch-text reader re-types as INTEGER).
            // Issue 2638 -- a list as `[a, b]`, which the seed reads as an array.
            // Issue 2640 -- the one projection every bake and the probe share.
            let resolved = nros_orchestration_ir::launch_param_text::baked_params(inst, fqn);
            // Issue 0052 — `qos_overrides.*` are NOT declared parameters: they
            // decompose into the node's QoS-override table. Until this, the
            // Rust path baked them as ordinary params and applied no QoS at
            // all, while the same model configured QoS on a C/C++ image.
            //
            // Issue 0303 — one shared lowering (the same crate the CLI
            // emitters use), and an override it cannot lower is a COMPILE
            // ERROR: an unknown policy or a misspelled role used to vanish,
            // leaving the image with different delivery semantics than the
            // model declares and nothing to read.
            let qos_overrides: Vec<QosOverride> = nros_orchestration_ir::qos_override::lower_all(
                resolved.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            )
            .map_err(|e| {
                syn::Error::new(model_lit.span(), format!("nros::main!: node `{fqn}`: {e}"))
            })?
            .into_iter()
            .map(|o| QosOverride {
                topic: o.topic,
                role: o.role,
                policy: o.policy,
                value: o.value,
            })
            .collect();
            let params: Vec<(String, String)> = resolved
                .into_iter()
                .filter(|(k, _)| !nros_orchestration_ir::qos_override::is_qos_override(k))
                .collect();

            // Remaps (issue 0255) — resolved rules ride the model verbatim; the
            // runtime seam does the `~`/relative expansion + matching.
            let remaps = remap_bakes_for(inst);

            // Identity: bare name + namespace from the FQN, by the one split
            // every road names a node by.
            let (namespace, bare) = nros_orchestration_ir::overlay::split_fqn(fqn);
            lowered_nodes.push(LoweredNode {
                pkg: pkg.clone(),
                params,
                remaps,
                qos_overrides,
                identity: Some(NodeIdentity::new(&bare, &namespace)),
                // phase-494 W2 — the rest is the C-ABI packs' image half of
                // the node, which a Rust entry does not render.
                ..Default::default()
            });

            node_namespaces.insert(bare.clone(), namespace.clone());
            node_instances.push(bare);
        }

        // issue 1676 — the contract's monitor rows, from the SAME derivation
        // the CLI's C/C++ emitters bake (`nros_orchestration_ir::
        // contract_monitors`), sliced to the nodes this entry keeps: the
        // model's rows cover every node of the SYSTEM, and a row whose node is
        // on another board would watch a publisher this image never creates.
        {
            use nros_orchestration_ir::contract_monitors::{
                age_rows, monitor_rows_with_tick, row_node_fqn,
            };
            let kept: BTreeSet<&str> = model
                .structure
                .nodes
                .keys()
                .filter(|f| keep(f))
                .map(String::as_str)
                .collect();
            let to_err = |e: nros_orchestration_ir::contract_monitors::ContractRowError| {
                syn::Error::new(
                    model_lit.span(),
                    format!("nros::main!: model `{}`: {e}", model_path.display()),
                )
            };
            // GitHub #6791 -- with the image's kernel tick, as the C/C++ roads.
            let tick_us = image_tick_us(&model_system_toml(&model, bringup_dir))
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            contract_rows.0 = monitor_rows_with_tick(&model, tick_us)
                .map_err(to_err)?
                .into_iter()
                .filter(|r| kept.contains(row_node_fqn(&r.fqn)))
                .collect();
            contract_rows.1 = age_rows(&model)
                .map_err(to_err)?
                .into_iter()
                .filter(|r| kept.contains(row_node_fqn(&r.fqn)))
                .collect();
            companion_rows =
                nros_orchestration_ir::e2e_companion::companion_rows(&model, |n| kept.contains(n))
                    .map_err(to_err)?;
            // GitHub #7573 -- the runtime keeps a deadline for each of these
            // rows, the same rows the analysis charges. A reaction on another
            // node has no executor to run in; it is said, never dropped.
            qos_deadline_rows =
                nros_orchestration_ir::qos_deadline::runtime_rows(&model, |n| kept.contains(n));
            // GitHub #7749 -- a weakly-hard callback the executor cannot watch
            // is said, never refused: the analysis admitted it either way.
            let miss =
                nros_orchestration_ir::miss_window::miss_window_rows(&model, |n| kept.contains(n));
            for (callback, why) in &miss.unwatched {
                eprintln!(
                    "nros::main!: callback '{callback}' tolerates deadline misses, but its miss \
                     window is not monitored on this image: {why}"
                );
            }
            miss_window_rows = miss.rows;
            for (sub, reaction) in nros_orchestration_ir::ftti_budget::qos_deadline_unwired(&model)
                .into_iter()
                .filter(|(sub, _)| {
                    kept.contains(nros_orchestration_ir::contract_monitors::row_node_fqn(sub))
                })
            {
                eprintln!(
                    "nros::main!: subscriber '{sub}' reacts to a missed deadline with '{reaction}', \
                     a path on another node; no executor here can run it, so no deadline is \
                     kept for it. Put the reaction path on the subscriber's node."
                );
            }
            if !model.contracts.hazards.is_empty() {
                hazard_model = Some(model.model.clone());
            }
            // phase-462 W4 -- a mode is a variant of these rows, refused here
            // when it would change which endpoints are watched.
            let variants =
                nros_orchestration_ir::mode_variants::all_variants_with_tick(&model, tick_us)
                    .map_err(|e| {
                        syn::Error::new(
                            model_lit.span(),
                            format!("nros::main!: model `{}`: {e}", model_path.display()),
                        )
                    })?;
            for (v, rows, ages) in variants {
                mode_rows.push((
                    v.name,
                    rows.into_iter()
                        .filter(|r| kept.contains(row_node_fqn(&r.fqn)))
                        .collect(),
                    ages.into_iter()
                        .filter(|r| kept.contains(row_node_fqn(&r.fqn)))
                        .collect(),
                ));
            }
        }
        // Issue 0257 — count the callback slots the SLICED node set needs. Same
        // `keep` predicate as the walk above, so a per-board/per-host entry
        // sizes for the nodes it actually registers, not the whole system.
        // phase-307 W4 (second half) — `max(model_wiring, recorded)` per node,
        // through the SAME shared rule the CLI bake uses. The model cannot see
        // timers; on a board that honors per-entry sizing this derived value IS
        // the executor's capacity, so a one-sub/five-timer node sized from the
        // model alone dies at boot on its third timer. `nros sync` (W2) is what
        // makes the sidecars dependable; absence just falls back to the bound.
        let recorded = crate::source_metadata_sidecars::collect(&manifest_dir);
        tracked.extend(recorded.paths.iter().cloned());
        // GitHub #7683 -- a launch variant that cannot be read would size this
        // executor from another variant's count.
        if let Some(why) = recorded.errors.first() {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("nros::main!: {why}"),
            ));
        }
        // Callback groups → sched task, over the SAME `keep` set as the walk
        // above: the groups the node's CODE states (the sidecar `nros sync`
        // wrote, `callbacks[].group` — the Rust spelling of the cmake
        // `CALLBACK_GROUPS` keyword), each on the sched task the model binds it
        // to (`<fqn>/<group>`; a whole-node `<fqn>` binding assigns the default
        // group) or, unbound, on the default sched task.
        // issue 2432 — this read the bindings ALONE, so a Rust node whose code
        // names its groups and whose `system.toml` binds none reached the
        // derivation groupless and the image ran on one task, where its C/C++
        // twins derived a schedule. Built by the shared
        // `entry_groups::model_node_groups`, the same row builder as
        // `codegen entry`, so the parity test measures this map.
        node_groups.extend(nros_orchestration_ir::entry_groups::model_node_groups(
            &model,
            |f| keep(f),
            |pkg, exec| {
                recorded
                    .groups
                    .get(&(pkg.to_string(), exec.to_string()))
                    .cloned()
                    .unwrap_or_default()
            },
        ));
        model_callbacks = nros_orchestration_ir::executor_sizing::count_callbacks_with_recorded(
            &model,
            |fqn| keep(fqn),
            |pkg, exec| {
                recorded
                    .slots
                    .get(&(pkg.to_string(), exec.to_string()))
                    .copied()
                    .unwrap_or(0)
            },
        );
        if idents.is_empty() {
            return Err(syn::Error::new(
                model_lit.span(),
                format!(
                    "nros::main!(model = …): SystemModel `{}` places no nodes on board \
                     `{board_key}` — check the launch file the image resolves",
                    model_path.display()
                ),
            ));
        }

        // Sched tasks: convert the model's execution sched tasks for this RTOS and resolve
        // the table via the SHARED nros-orchestration-ir path.
        // issue 1426 — the AUTHORED half and the DERIVED half are one table,
        // not an if/else. This was the third site spelling the precedence as
        // `model.execution.tasks.is_empty()`, and the third site to get the
        // same thing wrong: a model that authored one sched task derived nothing for
        // any other node, however much contract those nodes carried. Rules and
        // the shared predicate: `derive::placement_is_unauthored`.
        let mut sched_tasks = authored_sched_tasks(&model, &rtos).map_err(|e| {
            syn::Error::new(
                model_lit.span(),
                format!("nros::main!: contract deadline policy: {e}"),
            )
        })?;
        // issue 0438 — remember that sched tasks were AUTHORED, so a collapse to the
        // degenerate default below can be reported instead of taken.
        authored_sched_task_names = model.execution.tasks.keys().cloned().collect();
        let mut overrides: Vec<nros_orchestration_ir::NodeOverride> = Vec::new();

        // issue 2432 — say which it did. A declined derivation prints ONE line
        // naming why; a derived one prints its table below.
        let declined = nros_orchestration_ir::entry_groups::declined(&model, &rtos, &node_groups);
        // RFC-0151 D4 -- the leaf's (or claiming bringup's) `[lints]` table.
        let lint_opts = nros_rt_driver::Options {
            lints: match &leaf_decl {
                Some(l) => {
                    nros_rt_driver::lint_table(&l.lints, &l.origin_path().display().to_string())
                        .map_err(|e| {
                            syn::Error::new(model_lit.span(), format!("nros::main!: {e}"))
                        })?
                }
                None => Vec::new(),
            },
            ..Default::default()
        };
        // GitHub #7556 follow-up -- each companion row states what a plain
        // subscription on it gets at registration (NROS-0067), from the same
        // `[lints]` table and safety profile as every other lint.
        nros_orchestration_ir::e2e_companion::apply_plain_level(
            &mut companion_rows,
            nros_rt_driver::plain_subscription_level(&model, &lint_opts),
        );
        // GitHub #7058 -- an expansion with no callback group says when its
        // contract states timing that nothing then analyses.
        if let Some(why @ nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups) =
            &declined
        {
            eprintln!("nros::main!: {why}");
            let no_facts = nros_orchestration_ir::image_facts::ImageFacts::default();
            let d = nros_rt_driver::declined(
                "nros::main!",
                &nros_rt_driver::Inputs {
                    model: &model,
                    callback_groups: &node_groups,
                    facts: &no_facts,
                },
                &nros_rt_driver::Target {
                    rtos: &rtos,
                    priority_plan: None,
                },
                why,
                &lint_opts,
            );
            d.report
                .print()
                .map_err(|e| syn::Error::new(model_lit.span(), e))?;
        }
        // RFC-0151 D6 (GitHub #6326) -- the contract-level checks the CLI's
        // roads make, by the same driver call, before anything expands: the
        // contract's QoS against the `qos_overrides.*` parameters (phase-454
        // W7), every hazard's FTTI (phase-462 W3a), the S1 stop on a safety
        // image (phase-509 P4) and the contract's fault reaction (phase-462
        // W2). A rule on one of the bake roads alone is not a rule. GitHub
        // #6812 -- made once this expansion knows whether it derives the
        // schedule: a release derived later is left to the driver when it
        // runs below: its fixed point bounds it, or the driver re-makes the
        // refusal.
        contract_stop(
            &model,
            declined.is_none(),
            &model_path.display().to_string(),
        )
        .map_err(|e| syn::Error::new(model_lit.span(), e))?;
        // GitHub #7058 -- every sched task authored: the authored levels are
        // analysed as written, and nothing is applied.
        if let Some(why @ nros_orchestration_ir::entry_groups::Declined::PlacementAuthored { .. }) =
            &declined
        {
            eprintln!("nros::main!: {why}");
            let facts = image_facts_from_adapter(&manifest_dir, image.as_deref(), &mut tracked)
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            let d = nros_rt_driver::declined(
                "nros::main!",
                &nros_rt_driver::Inputs {
                    model: &model,
                    callback_groups: &node_groups,
                    facts: &facts,
                },
                &nros_rt_driver::Target {
                    rtos: &rtos,
                    priority_plan: None,
                },
                why,
                &lint_opts,
            );
            d.report
                .print()
                .map_err(|e| syn::Error::new(model_lit.span(), e))?;
        }
        if declined.is_none() {
            // #6375 -- the facts the CLI resolved for this image from its RMW's
            // descriptor, read from the adapter crate it wrote them into: the
            // system and entry roads state the same ones, from the same producer.
            let facts = image_facts_from_adapter(&manifest_dir, image.as_deref(), &mut tracked)
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            // phase-296 W5.13 follow-up — an UNAUTHORED placement is DERIVED
            // from the contract layer via the SAME shared core the CLI's
            // codegen-system uses (`nros-orchestration-ir::derive`), so a
            // pure-cargo Rust entry gets an identical table. A contract-less
            // model derives nothing and stays as it was.
            let mut compiled = nros_rt_driver::compile(
                &nros_rt_driver::Inputs {
                    model: &model,
                    callback_groups: &node_groups,
                    facts: &facts,
                },
                &nros_rt_driver::Target {
                    rtos: &rtos,
                    priority_plan: None,
                },
                &lint_opts,
            );
            // Issue 1537 - `derive_sched_tasks_from_contracts` allocates out of the
            // sched task key's projection, which for Zephyr is the Kconfig DEFAULTS
            // (pool.app [5, 14]). An image with a different band gets a table
            // above or inside its own transport (issue 0623's inversion), so a
            // Zephyr expansion that can see the image's `.config` re-allocates
            // out of THAT image's plan - the same classification the CMake
            // roads use (issue 1508). Only when something was ALLOCATED - a
            // `derived-<node>` sched task (rule 4) or a placement for a named,
            // unplaced sched task (issue 1426 rule 2): an image that allocates
            // nothing must not start failing on its `.config`.
            if !compiled.schedule.sched_tasks.is_empty() || !compiled.schedule.placements.is_empty()
            {
                if let Some(plan) = zephyr_image_plan_from_env(
                    &rtos,
                    model_lit.span(),
                    &mut tracked,
                    &mut track_dotconfig_env,
                )? {
                    compiled = nros_rt_driver::compile(
                        &nros_rt_driver::Inputs {
                            model: &model,
                            callback_groups: &node_groups,
                            facts: &facts,
                        },
                        &nros_rt_driver::Target {
                            rtos: &rtos,
                            priority_plan: Some(&plan),
                        },
                        &lint_opts,
                    );
                }
            }
            // phase-562 W10 -- an RTIC image has no RTOS sched-task key, so the
            // plan above is the no-RTOS one: one level, nothing allocated. Its
            // levels are RTIC software tasks, so they are allocated out of the
            // board's own RTIC plan (`rtic_priority_plan`).
            if matches!(framework, Framework::Rtic)
                && let Some(spec) = board_type.as_deref().and_then(rtic_board_spec_for)
            {
                compiled = nros_rt_driver::compile(
                    &nros_rt_driver::Inputs {
                        model: &model,
                        callback_groups: &node_groups,
                        facts: &facts,
                    },
                    &nros_rt_driver::Target {
                        rtos: &rtos,
                        priority_plan: Some(&rtic_priority_plan(&spec)),
                    },
                    &lint_opts,
                );
            }
            let report = compiled.report("nros::main!");
            let derived = compiled.schedule;
            // Fail-loud: surface every recorded weakening at expansion time
            // (build stderr) — the macro has no runtime channel for these.
            // RFC-0151 D4: the driver codes and levels every finding; this
            // road prints them, and a finding at `deny` stops the expansion. A
            // refusal is one, at `forbid`: a safety image whose schedule
            // cannot back its guarantee does not expand.
            for line in &report.lines {
                eprintln!("{line}");
            }
            if let Some(error) = report.error {
                return Err(syn::Error::new(model_lit.span(), error));
            }
            for name in &derived.groupless_notes {
                eprintln!(
                    "nros::main!: derived-schedule note — node '{name}' declares no \
                     callback groups; it stays on the default sched task"
                );
            }
            for s in &derived.shadowed {
                // RFC-0079
                eprintln!(
                    "nros::main!: authored priority wins — {} [priority]: \
                     `[tasks.{}]` authors priority {} for this board, so it wins; the \
                     contract's rank would have allocated {}. Remove every platform \
                     sub-table from that sched task to have the priority allocated instead.",
                    s.node, s.sched_task, s.authored, s.allocated
                );
            }
            for line in nros_orchestration_ir::entry_groups::derived_lines(&derived, &rtos) {
                eprintln!("nros::main!: {line}");
            }
            sched_tasks.extend(derived.sched_tasks);
            for (sched_task, spec) in derived.placements {
                if let Some(def) = sched_tasks.get_mut(&sched_task) {
                    nros_orchestration_ir::install_placement(def, &rtos, spec);
                }
            }
            overrides = derived.overrides;
            // phase-509 P5 (RFC-0108 D2) -- each ranked node's normalised rank,
            // seeded before its `register` (`render_register_calls`): the Rust
            // twin of the C/C++ packs' `nros_cpp_bind_node_rank`, from the one
            // normalisation both use. P2 left this road at rank 0.
            let ranks = nros_orchestration_ir::levels::node_ranks(
                &derived.realized,
                nros_orchestration_ir::rtos_realizer::sched_caps_for(&rtos).low_number_is_high,
            );
            for n in &mut lowered_nodes {
                let Some(fqn) = n.identity_pair().map(|(name, ns)| {
                    if ns == "/" || ns.is_empty() {
                        format!("/{name}")
                    } else {
                        format!("{ns}/{name}")
                    }
                }) else {
                    continue;
                };
                n.rank = ranks.iter().find(|(f, _)| *f == fqn).map(|(_, r)| *r);
            }
        }

        if !sched_tasks.is_empty() {
            let component_names: BTreeSet<&str> =
                node_instances.iter().map(String::as_str).collect();
            let mut table = resolve_sched_tasks(
                &sched_tasks,
                &overrides,
                &component_names,
                &node_groups,
                &rtos,
            )
            .map_err(|e| {
                syn::Error::new(
                    model_lit.span(),
                    format!("nros::main!: sched task resolution: {e}"),
                )
            })?;
            // Issue 2019 -- a level that authors no stack takes its largest
            // member's (`[[component]] stack_bytes`, from the overlay beside
            // the model) plus the port's worker frame, the C headers'
            // `NROS_LEVEL_STACK_BYTES(member)`.
            // GitHub #6753 -- over the TARGET's pointer width, which the
            // build's sizing descriptor states; unknown, the widest frame.
            nros_orchestration_ir::derive_level_stacks(
                &mut table,
                &model.overlay.component_stacks,
                &rtos,
                descriptor_pointer_bytes(),
            )
            .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            nros_orchestration_ir::validate_sched_task_platform_applicability(&table, &rtos)
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            // GitHub #7058 -- a priority the board's kernel does not have.
            for warning in nros_orchestration_ir::check_sched_task_priorities(
                &table,
                &rtos,
                board_descriptor.as_ref().and_then(|d| d.priorities),
            )
            .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?
            {
                eprintln!("nros::main!: warning: {warning}");
            }
            // Issue 2732 -- the build sized the allocator that holds these
            // stacks (the ThreadX byte pool) from what the sizing descriptor
            // states; this table must spawn exactly that.
            check_spawned_task_stacks(&table, board_family)
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            // Issue 2527 -- the C/C++ entry road's spin-period rule, from the
            // same function: an unset spin period is the sched task's fastest
            // member release, and an authored one slower than that is refused
            // (a member timer would otherwise fire at the spin rate). Before,
            // this road baked an unset one as 1000 us and kept a slow one.
            for note in
                nros_orchestration_ir::spin_period::apply_model_spin_periods(&model, &mut table)
                    .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?
            {
                eprintln!("nros::main!: {note}");
            }
            // phase-462 W4c -- a mode moves its derived sched tasks' deadlines, and
            // its switch must fit its reaction budget at the slowest sched task's
            // spin. Both refusals are the bake's, before anything is emitted.
            if !mode_rows.is_empty() {
                let mode_err = |e: nros_orchestration_ir::mode_variants::ModeError| {
                    syn::Error::new(
                        model_lit.span(),
                        format!("nros::main!: model `{}`: {e}", model_path.display()),
                    )
                };
                mode_sched_task = nros_orchestration_ir::mode_variants::mode_sched_task_deadlines(
                    &model,
                    &rtos,
                    &node_groups,
                )
                .map_err(mode_err)?;
                let periods: Vec<(String, u64)> = table
                    .sched_tasks
                    .iter()
                    .map(|t| {
                        (
                            t.name.clone(),
                            t.spin_period_us.or(t.period_us).unwrap_or(0),
                        )
                    })
                    .collect();
                nros_orchestration_ir::mode_variants::check_switch_latency(&model, &periods)
                    .map_err(mode_err)?;
                mode_switch = nros_orchestration_ir::mode_variants::mode_switch_rows(&model);
            }
            resolved_sched_tasks = Some(table);
        }

        // phase-509 P8 (RFC-0108 D8.3) -- refuse a blocking call whose server
        // cannot preempt the client, the same refusal the CLI's entry emitter
        // and codegen-system make. Until P9 a level is a sched task; no table is one
        // level.
        {
            use nros_orchestration_ir::blocking_calls::ImageLevels;
            let members = node_instances.iter().map(String::as_str);
            let levels = match &resolved_sched_tasks {
                Some(t) => ImageLevels::from_sched_tasks(
                    t,
                    nros_orchestration_ir::rtos_realizer::sched_caps_for(&rtos).low_number_is_high,
                    members,
                ),
                None => ImageLevels::one_level(members),
            };
            let refused = |e: String| {
                syn::Error::new(
                    model_lit.span(),
                    format!("nros::main!: model `{}`: {e}", model_path.display()),
                )
            };
            // GitHub #6326 -- the driver codes and levels them (RFC-0151 D6).
            nros_rt_driver::check_calls(&model, &levels, &lint_opts)
                .report("nros::main!")
                .print()
                .map_err(refused)?;
        }

        // The param-services capability and the axis asserts from the model.
        // The managed nodes were read in the loop above.
        let model_caps = model_capabilities(&model)
            .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
        param_services_enabled = model_caps.param_services;
        param_store_enabled = model_caps.param_store;
        launch_axis_asserts = model_axis_assert_tokens(&model_caps);
        // phase-486 W8 — the bringup's system.toml is still TRACKED (a change
        // re-runs the macro), and a retired table in it is refused by name. It
        // used to be read here for `[param_services]` (issue 0274: sugar for the
        // feature, plus a `node = "<name>"` executor identity). That read
        // predated the overlay; the switch now arrives through
        // `model_capabilities`, and `node` was never reachable: the strict
        // `SystemToml` schema `nros sync` parses first refused it.
        //
        // The file is the one the model was RESOLVED against (`meta.inputs`),
        // so per-target system tomls are honoured. Issue 0293 — those paths are
        // recorded RELATIVE to the bringup package; older models carry an
        // absolute one; accept both, absolute first.
        let system_toml_path = model_system_toml(&model, bringup_dir);
        if system_toml_path.exists() {
            tracked.push(system_toml_path.clone());
            if let Ok(raw) = nros_system_include::read_to_string(&system_toml_path)
                && let Ok(doc) = raw.parse::<toml::Table>()
            {
                nros_orchestration_ir::retired_tables::refuse_retired_tables(
                    &doc,
                    &system_toml_path,
                )
                .map_err(|e| syn::Error::new(model_lit.span(), format!("nros::main!: {e}")))?;
            }
        }

        idents
    } else {
        match &args.launch {
            None => {
                // Form 1 / Form 2 — single-node self-bringup. Use this
                // pkg's own name as the register target. The codegen-
                // emitted ident is snake_case; we read CARGO_PKG_NAME and
                // sanitise via the same `-` → `_` rule the existing
                // `nros::node!()` macro uses (see `lib.rs::sanitize_pkg_name_for_symbol`).
                //
                // The bin target depends on the lib target of the same
                // pkg via Cargo's automatic `extern crate <my_pkg>;`,
                // so `<my_pkg>::register(runtime)?;` resolves at build
                // time.
                let pkg_name = entry_env("CARGO_PKG_NAME")
                    .and_then(|v| v.into_string().ok())
                    .ok_or_else(|| {
                        syn::Error::new(Span::call_site(), "nros::main!: CARGO_PKG_NAME not set")
                    })?;
                let crate_ident = pkg_to_crate_ident(&pkg_name);
                // Form 1 self-bringup is opt-in: the user's lib crate
                // must expose a `pub fn register(runtime)`. If this
                // Entry pkg is binary-only (no companion lib), the
                // emitted `<this_pkg>::register(...)` will fail to
                // compile with a clear error; we don't try to detect
                // that here.
                vec![Ident::new(&crate_ident, Span::call_site())]
            }
            Some(launch_lit) => {
                // Unreachable: phase-330 W7 normalizes `launch = …` into the
                // `model = …` arm (and `.take()`s it) before this match.
                return Err(syn::Error::new(
                    launch_lit.span(),
                    "nros::main!: internal error — `launch` survived W7 normalization",
                ));
            }
        }
    };

    // Issue 1766 — the self-bringup arm (Form 1 / Form 2) has no model, but a
    // leaf still DECLARES its capability axes in `system.toml`'s
    // `[system] features`, the key the launch arm reads from the model and the
    // sizing descriptor reads from the leaf. They used to be dropped here in
    // silence: no services, no const-assert, while the descriptor sized the
    // queryable pool and carved the parameter store for them.
    let leaf_axis_asserts = wire_leaf_axes(&args, &manifest_dir, leaf_decl.as_ref(), &mut tracked)?
        .map_or_else(proc_macro2::TokenStream::new, |caps| {
            param_services_enabled |= caps.param_services;
            param_store_enabled |= caps.param_store;
            if caps.lifecycle_autostart.is_some() {
                lifecycle_code = caps.lifecycle_autostart;
            }
            leaf_axis_assert_tokens(&caps)
        });
    // RFC-0128 D2 — how many lifecycle machines this image registers: one per
    // managed node on the launch arm, the self-bringup's one node on the other.
    let lifecycle_machines = node_lifecycle.iter().filter(|c| c.is_some()).count()
        + usize::from(lifecycle_code.is_some());
    // Issue 1766 — RTIC splices the nodes into a framework `#[init]` and emits
    // neither the parameter nor the lifecycle services, on EITHER arm. A
    // declaration it cannot honour is refused, never dropped.
    if framework == Framework::Rtic
        && (param_services_enabled || param_store_enabled || lifecycle_machines > 0)
    {
        // Issue 1766 -- a declaration the entry would drop in silence. The
        // stock node interfaces reach here only when a table STATES them:
        // the default for an RTIC image is none (issue 2772,
        // `nros_orchestration_ir::FRAMEWORKS_WITHOUT_NODE_SERVICES`), until
        // issue 2559 gives the entry the services.
        return Err(syn::Error::new(
            Span::call_site(),
            format!(
                "nros::main!: this system declares {} but the {} framework entry does not \
                 register the runtime's parameter or lifecycle services, so the declaration \
                 would be dropped in silence. An RTIC image gets the parameter services \
                 only where a table states them: remove `node_interfaces = \"stock\"` \
                 or set `node_interfaces = \"none\"` on the image, remove the axis from \
                 `[system] features`, or deploy on a board whose entry runs the \
                 OwnedSpin or Zephyr shape.",
                match (
                    param_services_enabled || param_store_enabled,
                    lifecycle_machines > 0,
                ) {
                    (true, true) if param_store_enabled => "`params` and `lifecycle`",
                    (true, false) if param_store_enabled => "`params`",
                    (true, true) => "`param_services` and `lifecycle`",
                    (true, false) => "`param_services`",
                    _ => "`lifecycle`",
                },
                "RTIC",
            ),
        ));
    }

    // RFC-0109 D8 (phase-514 W3) — the session properties the CLI lowered from
    // the bringup's RMW file, handed over as one backend-neutral text
    // (`session_properties::ENV`), baked as a static table and installed
    // before the board opens its session. Only a leaf-declared entry reads it.
    let session_props: Vec<(String, String)> = match &leaf_decl {
        Some(_) => {
            use nros_orchestration_ir::session_properties as sp;
            match sp::decode(&std::env::var(sp::ENV).unwrap_or_default()) {
                Ok(p) => p,
                Err(e) => {
                    return Err(syn::Error::new(proc_macro2::Span::call_site(), e));
                }
            }
        }
        None => Vec::new(),
    };

    // Issue 2587 (phase-580 W3) — a tracked `system.toml` is read EXPANDED,
    // so every fragment it includes is an input too: an edit to one must
    // re-expand this macro, or the image keeps the old value while reading
    // as fresh.
    track_system_toml_fragments(&mut tracked);

    // De-duplicate the tracked list — pkg-index walks can revisit
    // a pkg dir's `package.xml` from multiple paths.
    tracked.sort();
    tracked.dedup();

    // --- Emit ---
    let mut tracked_consts: Vec<proc_macro2::TokenStream> = tracked
        .iter()
        .filter_map(|p| {
            // Skip non-existent paths. The macro may have stuffed a
            // path that the filesystem doesn't surface (e.g. a missing
            // `package.xml` when build_pkg_index synthesised a dir).
            // `include_bytes!` on a missing path is a hard compile
            // error, so be defensive.
            if !p.exists() {
                return None;
            }
            let s = p.to_string_lossy().into_owned();
            let lit = LitStr::new(&s, Span::call_site());
            Some(quote! {
                const _: &[u8] = ::core::include_bytes!(#lit);
            })
        })
        .collect();
    if track_dotconfig_env {
        tracked_consts.push(quote! {
            const _: ::core::option::Option<&str> = ::core::option_env!("DOTCONFIG");
        });
    }
    // RFC-0135 D2 -- the board type above is read at EXPANSION, which cargo's
    // dep-info cannot see; naming it here records it as an `env-dep`, so a
    // changed type (or a switched board) re-expands the entry.
    tracked_consts.push(quote! {
        const _: ::core::option::Option<&str> = ::core::option_env!("NROS_BOARD_TYPE");
    });
    // Issue 2700 -- the image read at expansion picks the model's switches
    // (and the bridge file), so a changed image re-expands the entry.
    tracked_consts.push(quote! {
        const _: ::core::option::Option<&str> = ::core::option_env!("NROS_IMAGE");
    });

    // phase-432 W2.4 — one `LoweredNode` per register call, whatever arm
    // produced the idents. The self-bringup arm has no launch facts, so its
    // node is BARE rather than absent: every field is still written, which is
    // the reset discipline `render_register_calls` documents.
    let entry_nodes: Vec<LoweredNode> = pkg_idents
        .iter()
        .enumerate()
        .map(|(i, ident)| match lowered_nodes.get(i) {
            Some(n) => n.clone(),
            None => LoweredNode::bare(&ident.to_string()),
        })
        .collect();
    // RFC-0128 D2 — a managed node's machine is registered right after the
    // node's own `register` call, inside the same statement list, so a
    // multi-sched-task entry registers it on the level that builds the node.
    let register_calls: Vec<proc_macro2::TokenStream> = render_register_calls(&entry_nodes)
        .into_iter()
        .zip(entry_nodes.iter().enumerate())
        .map(
            |(call, (i, node))| match node_lifecycle.get(i).copied().flatten() {
                Some(code) => {
                    let lc = lifecycle_node_call_tokens(node, code);
                    quote! { #call #lc }
                }
                None => call,
            },
        )
        .collect();
    // Node count for the Zephyr framework boot banner (literal baked at
    // expansion time so the runtime body needs no extra import).
    let num_register_calls = register_calls.len();

    // phase-446 W6 -- hand the executor the parameters each deployed node's
    // contract declares, BEFORE any node registers, so a node whose code
    // declares a name its contract does not (or with another type) refuses
    // registration naming the node, the parameter and the contract. Only with
    // `[param_services]` or `params`: without a store no parameter is declared
    // at all.
    let declared_params_call: proc_macro2::TokenStream =
        if (param_services_enabled || param_store_enabled) && !declared_nodes.is_empty() {
            let store_axis = if param_store_enabled {
                "params"
            } else {
                "param_services"
            };
            let node_lits = declared_nodes.iter().map(|n| {
                let f = LitStr::new(&n.fqn, Span::call_site());
                let c = LitStr::new(&n.contract, Span::call_site());
                quote! { (#f, #c) }
            });
            let row_lits = declared_nodes.iter().flat_map(|n| {
                n.params.iter().map(move |(name, ty)| {
                    let f = LitStr::new(&n.fqn, Span::call_site());
                    let p = LitStr::new(name, Span::call_site());
                    let t = nros_orchestration_ir::declared_params::ros_type_code(*ty);
                    quote! { (#f, #p, #t) }
                })
            });
            quote! {
                runtime
                    .apply_declared_params(&[ #( #node_lits ),* ], &[ #( #row_lits ),* ])
                    .map_err(|reason| {
                        ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                            name: #store_axis,
                            reason,
                        }
                    })?;
            }
        } else {
            quote! {}
        };

    // RFC-0128 D2 (phase-554 W2) — lifecycle wiring. The launch arm's managed
    // nodes are wired inside their own register calls (above); this stream
    // carries the feature assert for them, and the self-bringup arm's one
    // call. Empty when the image has no managed node.
    let lifecycle_call = lifecycle_call_tokens(lifecycle_machines > 0, lifecycle_code);

    // Phase 264 W4b -- `[param_services]` wiring: when `system.toml` declares it, register
    // the 6 ROS 2 parameter services and create the param store, BEFORE the per-node
    // `register` calls. No-op token stream when absent. `apply_param_services` is a no-op
    // unless the Entry enabled `nros/param-services`, so this is inert without the feature.
    // issue 1272 -- it takes no parameters. Each node's launch `<param>` initials ride
    // `runtime.params` into that node's `register` call (`render_register_calls`) and are
    // seeded on the node its `create_node` builds. They used to be flattened into one list
    // here and all declared on the executor's primary node.
    // issue 0274 — `spin = "forever"` swaps the env-gated bounded spin for an
    // unbounded loop (production hosted entries opt in at source).
    //
    // issue 1381 — the `#[cfg]` moved INSIDE this token stream, because the
    // call and the function it names appear or vanish together. Left outside,
    // an empty `hosted_spin_call` would hand the attribute to the
    // `::core::result::Result::Ok(())` that follows it in the closure, which is
    // a silently different program rather than a compile error.
    let hosted_spin_call: proc_macro2::TokenStream = if !entry_links_std {
        quote! {}
    } else if args.spin_forever {
        // issue 1439 — `forever` is the DEFAULT, not a lock: a positive
        // `NROS_ENTRY_SPIN_MS` still bounds it, which is what the C and C++
        // funnels already do (`component_spin_loop`). Generated workspace
        // entries now say `spin = "forever"`, and ~10 runtime tests drive
        // those same binaries with a bounded budget.
        quote! {
            #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
            __nros_hosted_spin_default_forever(runtime)?;
        }
    } else {
        quote! {
            #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
            __nros_hosted_spin_if_requested(runtime)?;
        }
    };

    // Issue 2777 -- the road that carries the store's size, as one command a
    // reader can paste: a leaf's own image when the macro knows it, else the
    // CLI. Printed beside the shared refusal text when the carve check fails.
    let carve_road_hint = match leaf_decl.as_ref().and_then(|l| l.image.as_deref()) {
        // The path is relative to the PACKAGE, which is where `nros configure`
        // writes it: for a leaf that is also a workspace member, a reader at
        // the workspace root would otherwise be handed a path that is not there.
        Some(id) => format!(
            "Build it with `nros build`, or with cargo after `nros configure`, in this \
             package's directory: `cargo build --config build/{id}/nros-cargo.toml`."
        ),
        None => {
            "Build it with `nros build`, which carries the store's size to this crate.".to_string()
        }
    };
    let carve_road_hint = panic_message_args(&carve_road_hint);
    let param_services_call: proc_macro2::TokenStream = if param_services_enabled {
        let param_services_msg = panic_message_args(&format!(
            "this system declares the `param_services` capability but this `nros` build \
             does not carry the `param-services` feature — the parameter services would \
             be silently dropped. {}",
            feature_remedy("param-services")
        ));
        quote! {
            // phase-314 — the system DECLARED `[param_services]`, so the entry
            // must carry the cargo feature. Without it `apply_param_services`
            // is a no-op: the build succeeds, the image boots, and
            // `ros2 param list` finds nothing. The declaration and the feature
            // used to be kept in sync by hand, and nothing said when they
            // weren't. This guard compiles in the ENTRY crate, so it sees the
            // entry's own feature set.
            const _: () = ::core::assert!(
                ::nros::__macro_support::PARAM_SERVICES_ENABLED,
                #param_services_msg
            );
            // Issue 2777 -- and the build must carve the store the services
            // write into. Zero means no road told `nros-params` this image has
            // one, and the runtime would ask the heap for the whole
            // crate-default store in one allocation. Refused here, naming the
            // knob, rather than at boot.
            const _: () = ::core::assert!(
                ::nros::__macro_support::PARAM_STORE_CARVED_SLOTS > 0,
                "{}",
                ::nros::__macro_support::PARAM_STORE_NOT_CARVED
            );
            const _: () = ::core::assert!(
                ::nros::__macro_support::PARAM_STORE_CARVED_SLOTS > 0,
                #carve_road_hint
            );
            // issue 0460 — see the lifecycle twin above.
            runtime.apply_param_services().map_err(|reason| {
                ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                    name: "param_services",
                    reason,
                }
            })?;
        }
    } else if param_store_enabled {
        // phase-461 W6 — the `params` axis: the store, before the per-node
        // `register` calls so each cell captures it (W4c), and no services.
        // Its feature is asserted with the other axes (`leaf_axis_asserts` /
        // `launch_axis_asserts`, `PARAM_STORE_ENABLED`).
        quote! {
            runtime.apply_param_store().map_err(|reason| {
                ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                    name: "params",
                    reason,
                }
            })?;
        }
    } else {
        quote! {}
    };
    // Issue 1766 — a Form-1 leaf's per-axis feature asserts ride in front of
    // the parameter services, so every arm that wires the capabilities also
    // checks them (the `const _` items are legal inside the closure body).
    let param_services_call =
        quote! { #leaf_axis_asserts #launch_axis_asserts #param_services_call };

    // Phase 228.G (RFC-0032 §5) — the OwnedSpin entry call. Multi-sched-task
    // (`[tasks.*]` present, more than the synthesized `default` sched task) emits
    // `<Board>::run_sched_tasks(SCHED_TASKS, SCHED_TASK_BACKING, register-only-closure)`; the board owns the
    // per-sched-task spin. Single-sched-task / no sched tasks keeps the unchanged
    // `BoardEntry::run` path (`setup` owns the bounded hosted spin) — so the
    // emitted TU is byte-identical to pre-228 for every current example.
    // Issue 0048 cause 1 — bake the deploy overlay from the leaf's deployment
    // identity (RFC-0098 D5: `system.toml`; the manifest
    // `[package.metadata.nros.deploy.<board>]` is refused). An entry with no leaf
    // declaration gets an all-`None` overlay, so `run_with_deploy` then
    // behaves exactly like `run`.
    let mut deploy_overlay_lit = match (&deploy_for_framework, &leaf_decl) {
        (Some(_), Some(leaf)) => overlay_from_leaf(leaf),
        _ => DeployOverlayLit::default(),
    };
    // Issue 0098 — a single-node launch names the primary session (the ROS graph
    // node name) after that node, instead of the board default `"node"`. With
    // multiple nodes they share one primary session, so naming it after one would
    // be wrong — per-node naming is the deferred multi-node piece, so leave the
    // overlay name unset and the board keeps `"node"`.
    if let [only] = node_instances.as_slice() {
        deploy_overlay_lit.node_name = Some(only.clone());
    }
    // With a file the file is the wiring (RFC-0109 D9): no locator is baked
    // beside it, and the link is its first endpoint's.
    if !session_props.is_empty() {
        deploy_overlay_lit.session_properties = true;
        deploy_overlay_lit.locator = None;
        deploy_overlay_lit.transport =
            nros_orchestration_ir::session_properties::endpoint(&session_props)
                .and_then(nros_orchestration_ir::leaf_system::link_kind_of_locator)
                .map(str::to_string);
    }
    let (session_props_static_ts, session_props_install_ts) =
        session_properties_tokens(&session_props);
    // The text is read at EXPANSION, which cargo's dep-info cannot see; naming
    // it in the expansion puts it there, so a changed (or removed) file
    // re-expands this entry rather than baking the old table.
    let session_props_track_ts = if leaf_decl.is_some() {
        let var = nros_orchestration_ir::session_properties::ENV;
        quote! { const _: ::core::option::Option<&str> = ::core::option_env!(#var); }
    } else {
        quote! {}
    };
    let deploy_overlay_ts = deploy_overlay_tokens(&deploy_overlay_lit);

    // Issue 0129 (RFC-0031 C5b amendment) — explicit backend register for the
    // Zephyr framework arm. On every OwnedSpin board the BOARD's boot path owns
    // `nros_rmw_<x>::register()` (Phase 248 C5a); Zephyr has no BoardEntry and
    // its board crate is NetworkWait-only, so registration must come from the
    // entry itself. `.init_array` ctors are compiled out on `target_os = "none"`
    // (this includes native_sim's `x86_64-unknown-none`), so without this emit
    // the CFFI registry stays empty and `Executor::open` fails
    // `Transport(ConnectionFailed)` (NoBackend). The entry deps the concrete
    // backend under its `rmw-<x>` feature (C5b), keeping the crate + this call
    // resolvable; unknown rmw names emit nothing (data-driven fallbacks).
    // The RMW is the leaf's (RFC-0098 D5 — `system.toml`'s image/system `rmw`,
    // else the retiring deploy table's), read by the same reader as the board.
    // RFC-0071 D11 (phase-506 W2, issue 1298) — the call itself comes from the
    // image's selection package, which `nros sync` generates from the backend's
    // `[rmw.provides.cargo]` statement; this macro names no backend. `gated`
    // keeps each call behind the entry's own `rmw-<x>` feature, so an entry
    // built with a Kconfig-chosen feature set still compiles.
    // RFC-0071 D15 — the ordinary arms' registration of the backends the image
    // links itself (see [`image_registration_call`]).
    let image_registration_ts = image_registration_call(&manifest_dir);

    let zephyr_rmw_register_ts: proc_macro2::TokenStream = deploy_for_framework
        .as_deref()
        .and(leaf_decl.as_ref())
        .and_then(|leaf| leaf.rmw.as_ref())
        .map(|_| match registration_source(&manifest_dir) {
            Some(import) => quote! {
                #import
                __nros_register_backends!(gated);
                // Issue 2354 / phase-531 W6 -- a backend with no Rust crate
                // (Cyclone DDS, a C++ library the Zephyr module compiles)
                // registers through the module's C hook. The `(gated)` arm
                // above calls it, emitted by the facade from the backend's
                // descriptor (`backend_link::is_cmake_only`), so this macro
                // names no hook and no backend.
            },
            None => no_selection_error("this Zephyr entry's backend registration"),
        })
        .unwrap_or_default();

    // Issue 2372 — the Zephyr arm's backend selector. Every backend a Zephyr
    // image registers comes from the entry (the `(gated)` arm above) or from
    // the module's `nros_app_register_backends()`, which registers the C entry
    // of the Kconfig-chosen MODULE backend. For an in-tree backend that is the
    // same backend again (same-name overwrite); for an out-of-tree one built
    // over a module backend (`acme` over zenoh, `[rmw.zephyr] module_backend`)
    // it is a SECOND backend, and with no selector the open would be
    // `Ambiguous` — or, as measured, pass only because `MAX_BACKENDS` is
    // derived as 1 and the gated arm registers first, so zenoh's registration
    // fails silently. The image's `rmw` is the answer it declared; this arm
    // never reads `NROS_BOOT_CONFIG` (`Context::baked()` leaves `rmw` empty),
    // so the selector goes on the executor config itself. The Kconfig render
    // refuses a Zephyr image whose `rmw` is an alias, so the name here is the
    // canonical one the backend registers under.
    let zephyr_rmw_selector_ts = zephyr_rmw_selector_tokens(
        deploy_for_framework
            .as_deref()
            .and(leaf_decl.as_ref())
            .and_then(|leaf| leaf.rmw.as_deref()),
    );

    // W4b — bake the single-node boot identity into a `NROS_BOOT_CONFIG` static
    // placed in the `.nros_boot_config` linker section (bare-metal only; hosted
    // gets a plain `#[unsafe(no_mangle)] #[used]` static that is still referenceable).
    // The static is emitted once, before `body_ts`, so `&NROS_BOOT_CONFIG`
    // resolves in every framework arm's `deploy_overlay_ts` use site.
    //
    // RFC-0071 D15 (phase-545 W3) — an image whose ENTRY registers its backend
    // (the `(image)` arm) also bakes that backend's name as its selector. The
    // board registers nothing for it, and the backend crate the entry links may
    // carry another backend's hosted self-registration with it: the
    // out-of-tree `acme` delegates to zenoh, whose `.init_array` ctor registers
    // `zenoh` too, and with two backends registered and no selector the open is
    // `Ambiguous`. The image's `rmw` is the answer it declared; `$NROS_RMW`
    // still outranks it (census mode forces the recorder that way). Every image
    // without the arm bakes exactly what it did before.
    let baked_rmw = deploy_overlay_lit
        .rmw
        .as_deref()
        .filter(|_| !image_registration_ts.is_empty());
    let boot_config_static_ts = boot_config_static_tokens(
        &deploy_overlay_lit,
        baked_namespace(&node_instances, &node_namespaces).as_deref(),
        baked_rmw,
    );

    // Phase 244.D1 — `target_os = "none"` entry shape for the OwnedSpin
    // framework. FreeRTOS has a C runtime that calls `main`,
    // so it keeps the `extern "C" fn main`. A pure bare-metal Cortex-M image
    // has no C runtime; its reset vector needs a `#[cortex_m_rt::entry]`. Both
    // funnel through the shared `__nros_entry_run`.
    // issue 1381 — every `std`-naming token the OwnedSpin entry emits, in one
    // place and behind one predicate. See [`hosted_std_scaffold_ts`].
    let hosted_std_scaffold_ts = hosted_std_scaffold_ts(entry_links_std);
    let c_runtime_main_cfg = c_runtime_main_cfg(entry_links_std);

    let none_entry_ts: proc_macro2::TokenStream =
        if is_baremetal_cortexm_deploy(deploy_for_framework.as_deref()) {
            // Issue 1305 — `entry` and `cortex_m` through the BOARD crate's
            // re-exports, not as crates of the entry's own: an entry need not
            // name `cortex-m-rt` or `cortex-m`, and one that does gets the same
            // crates either way (the board depends on both).
            quote! {
                #[cfg(target_os = "none")]
                #[#board_crate_root::entry]
                fn __nros_cortex_m_reset() -> ! {
                    // `run_with_deploy` loops forever on success (firmware
                    // lifetime) and exits via the board on spin error; reaching
                    // here means `setup()` returned `Err` before the spin loop.
                    let _ = __nros_entry_run();
                    loop {
                        #board_crate_root::cortex_m::asm::wfi();
                    }
                }
            }
        } else {
            quote! {
                #[cfg(target_os = "none")]
                #[unsafe(no_mangle)]
                pub extern "C" fn main() -> i32 {
                    match __nros_entry_run() {
                        ::core::result::Result::Ok(()) => 0,
                        ::core::result::Result::Err(_) => 1,
                    }
                }
            }
        };

    // phase-271 (issue 0110) — per-entry executor sizing from the entry's own
    // `[package.metadata.nros.entry] max_callbacks`. `None` → default sizing
    // (byte-identical to pre-271); `Some` → emit the `_sized` board entry so the
    // hosted board opens via `Executor::open_sized`.
    let declared_sizing = read_entry_executor_sizing(&manifest_dir.join("Cargo.toml"));
    // Issue 0257 — DERIVE the sizing from the model when the entry declares
    // none. Explicit metadata always wins (the user may know about timers the
    // model cannot see); a derived value only replaces the build default when
    // it is bigger, so every entry whose model has no wiring — i.e. every
    // in-tree example that authors no `<stem>.contract.yaml` beside its launch
    // file, which is 109 of 114 as of 2026-09-06 (issue 0973) — emits exactly
    // what it emitted before.
    // issue 0460 — CAPABILITY services consume callback slots too, and the
    // model does not count them: `[lifecycle]` registers five REP-2002 services
    // and `[param_services]` six, so a system declaring both needs eleven slots
    // beyond its nodes' own callbacks. `DEFAULT_MAX_CBS` is 4.
    //
    // This is why three `entry_matrix` cells died. The features workspace holds
    // ONE `system.toml` for every feature demo (rust cannot hold two systems —
    // phase-315 W1), so its `features = ["param_services", "lifecycle"]` is a
    // UNION and EVERY entry there emits both capabilities regardless of which
    // launch file it selected. Sized for its one node, the params entry then
    // failed `register_lifecycle_services()` — and the Zephyr entry dropped the
    // `Result`, so the image printed nothing after "Network ready".
    // `zephyr/rust/safety` passed throughout because `safety` is a BACKEND
    // feature that registers no services.
    //
    // phase-426 W3 — and the parameter half is PER NODE. The six services are
    // registered under each node's own FQN so `ros2 param list` enumerates the
    // image's nodes, so a two-node entry declaring `[param_services]` needs
    // twelve slots, not six. Sizing for one set is issue 0460's defect one node
    // over: the entry builds and the SECOND node's registration is the one that
    // fails. The multiplication has one home,
    // `executor_sizing::param_service_slots`.
    // RFC-0128 D1 — and the lifecycle half is per MANAGED node: each machine
    // serves its own five services.
    let capability_slots = lifecycle_machines
        * nros_orchestration_ir::executor_sizing::LIFECYCLE_SERVICE_SLOTS
        + usize::from(param_services_enabled)
            * nros_orchestration_ir::executor_sizing::param_service_slots(num_register_calls);
    let exec_sizing = executor_sizing_for(declared_sizing, model_callbacks + capability_slots)?;
    // Issue 0257 — the loud bake-time check. On a board that ignores the
    // per-entry sizing the capacity is whatever `NROS_EXECUTOR_MAX_CBS`
    // compiled in, which the macro cannot read — so assert it in the emitted
    // code against the real const rather than guessing here.
    let capacity_assert = executor_capacity_assert(
        model_callbacks,
        deploy_for_framework.as_deref(),
        exec_sizing,
    );

    // issue 0438 — a system that DECLARES `[tasks.*]` and binds no callback
    // group to any of them resolves to the degenerate single synthesized
    // `default` sched task, and the macro then emits the SINGLE-sched-task path. That is a
    // declaration being discarded, and it used to happen in silence: the
    // orchestration_sched_tasks_native fixture declared `[tasks.high]`/`[tasks.low]`
    // for months, emitted a single-sched-task binary, and the only visible symptom
    // was an E2E three layers away reporting a missing boot marker — which sent
    // the investigation to the board's print statements instead of here.
    //
    // Membership comes from `[[component]].group_tasks` (phase-273 W2 /
    // RFC-0047 moved it out of the package manifest). The fixture still carried
    // the pre-273 `callback_groups` form, which nothing reads any more, so the
    // sched tasks had no members. By this point the board slice is known non-empty —
    // an empty one already errored above — so authored-but-unbound really does
    // mean the sched tasks are dead declarations rather than sliced away.
    if !authored_sched_task_names.is_empty()
        && resolved_sched_tasks
            .as_ref()
            .is_some_and(|t| t.is_single_sched_task())
    {
        // Issue 0438 (phase-273 W2 / RFC-0047) -- `group_tasks` binds a group.
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!(
                "nros::main!: the system declares sched task(s) [{}] but no callback group is \
                 bound to any of them, so they resolve to a single default sched task and this \
                 entry would silently emit the SINGLE-sched-task path.\n  \
                 Bind groups with `[[component]] group_tasks = {{ <group> = \"<sched_task>\" }}` \
                 in `system.toml` (`callback_groups` in a node \
                 package's Cargo.toml is the retired form and is not read).\n  \
                 If the sched tasks are genuinely unused, delete them.",
                authored_sched_task_names.join(", ")
            ),
        ));
    }
    let multi_sched_task = resolved_sched_tasks
        .as_ref()
        .filter(|t| !t.is_single_sched_task());
    // GitHub #6664 -- a node whose callback groups run on two sched tasks. The
    // sched-task runner builds a node once per task it registers on, and this
    // road has no per-group dispatch inside one node (the C/C++ packs take the
    // sched-context path for it, `has_group_split_node`), so the image built
    // and then failed its boot as `NodeRegister("<pkg>")`. Refused here, by
    // name, instead.
    if let Some(table) = multi_sched_task
        && let Some(msg) = split_node_refusal(table)
    {
        return Err(syn::Error::new(proc_macro2::Span::call_site(), msg));
    }
    // Issue 1943 -- the sched-task closure runs once per sched task executor, and each
    // register call installs its component into a per-class store of
    // `NROS_RUNTIME_MAX_CLASS_INSTANCES` slots. Run unguarded, every sched task
    // installed every component, so a third sched task failed every one of them
    // (`NodeRegister`, the store's `-3`), and a node whose groups a sched task does
    // not run was still created there. A sched task now registers a node only when it
    // admits one of the node's groups -- the rule the C/C++ packs already apply
    // by building each sched task's setup from the nodes it names.
    let sched_task_register_calls: Vec<proc_macro2::TokenStream> = match multi_sched_task {
        Some(table) => sched_task_guarded_register_calls(&entry_nodes, &register_calls, table),
        None => register_calls.clone(),
    };
    // issue 1676 — install the contract's monitor tables (and arm the
    // `/diagnostics` reporter) on every executor this entry builds, BEFORE any
    // node exists: a publisher attaches its counter cell at create time.
    let (contract_items_ts, contract_monitors_call) = contract_monitor_tokens(
        &contract_rows,
        &mode_rows,
        multi_sched_task,
        &node_namespaces,
        hazard_model.as_ref(),
        &ModeTokens {
            sched_task: &mode_sched_task,
            switch: &mode_switch,
            single_sched_task: resolved_sched_tasks
                .as_ref()
                .filter(|t| t.is_single_sched_task())
                .and_then(|t| t.sched_tasks.first())
                .map(|t| t.name.as_str()),
        },
    );
    // GitHub #7325 -- the companion table is the process's, installed once
    // before the first executor's monitors (so before any subscription).
    // GitHub #7573 -- the deadline-released reactions, installed with it.
    let (contract_items_ts, contract_monitors_call) = {
        let (items, call) = qos_deadline_tokens(&qos_deadline_rows)?;
        (
            quote! { #contract_items_ts #items },
            quote! { #call #contract_monitors_call },
        )
    };
    // GitHub #7749 -- the miss windows, on the executors their callbacks run on.
    let (contract_items_ts, contract_monitors_call) = {
        let (items, call) =
            miss_window_tokens(&miss_window_rows, multi_sched_task, &node_namespaces)?;
        (
            quote! { #contract_items_ts #items },
            quote! { #contract_monitors_call #call },
        )
    };
    let (contract_items_ts, contract_monitors_call) = {
        let (items, call) = companion_tokens(&companion_rows)?;
        (
            quote! { #contract_items_ts #items },
            quote! { #call #contract_monitors_call },
        )
    };
    // phase-302 W4 (issue 0265) — reject multi-sched-task systems on targets with
    // no `run_sched_tasks` EARLY with a real diagnostic. Previously the deploy fell
    // back to the posix sched task rules and died later with a misleading
    // `MissingRtosSpec("posix")` or a raw missing-method compile error.
    // phase-562 W10 -- except an RTIC image, whose arm runs its derived levels
    // as one RTIC software task each (`rtic_level_plan`, which refuses what
    // the board cannot run).
    if multi_sched_task.is_some()
        && !matches!(framework, Framework::Rtic)
        && let Some(d) = deploy_for_framework.as_deref()
        && ["rtic", "baremetal", "bare-metal", "orin"]
            .iter()
            .any(|f| d.contains(f))
    {
        // Issue 0265.
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!(
                "target `{d}` does not support multi-sched-task execution (no run_sched_tasks): \
                 collapse the system to a single sched task or pick a sched-task board \
                 (posix/zephyr/freertos/nuttx/threadx families)."
            ),
        ));
    }
    let entry_call: proc_macro2::TokenStream = match multi_sched_task {
        Some(table) => {
            let sched_tasks_ts = sched_task_specs_tokens(table, &node_namespaces);
            let sched_task_backing_ts = sched_task_executor_backing_tokens(table);
            // issue 1598 — a board whose sched task runner takes each spawned sched task's
            // task memory (FreeRTOS) gets it as `.bss` statics too, through the
            // `_with_task_memory` twin; every other board keeps `run_sched_tasks`.
            let (run_sched_tasks_fn, task_memory_ts) =
                match sched_task_memory_tokens(table, board_family) {
                    Some(ts) => (quote! { run_sched_tasks_with_task_memory }, quote! { #ts, }),
                    None => (quote! { run_sched_tasks }, quote! {}),
                };
            quote! {
                <#board_path>::#run_sched_tasks_fn(
                    // Issue 0048 cause 1 — thread the deploy overlay into the
                    // multi-sched-task path too (firmware boards apply it to their boot
                    // `Config`; hosted boards ignore it).
                    &#deploy_overlay_ts,
                    #sched_tasks_ts,
                    // issue 1571 — the spawned sched tasks' executor backing, `.bss`.
                    #sched_task_backing_ts,
                    #task_memory_ts
                    |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
                        -> ::core::result::Result<
                            (),
                            ::nros::__macro_support::nros_platform::RuntimeError,
                        >
                    {
                        // Register-only: the board sets each sched task's
                        // `active_groups` filter and owns the spin loop.
                        // W4c — param services BEFORE the node registers, so the store
                        // exists when each cell captures it (cell → `ctx.parameter`).
                        #contract_monitors_call #declared_params_call #param_services_call
                        #( #sched_task_register_calls )*
                        #lifecycle_call
                        ::core::result::Result::Ok(())
                    },
                )
            }
        }
        None => {
            // The register/spin closure — identical for the sized + unsized
            // board calls below.
            let setup_closure = quote! {
                |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
                    -> ::core::result::Result<
                        (),
                        ::nros::__macro_support::nros_platform::RuntimeError,
                    >
                {
                    // W4c — param services BEFORE the node registers, so the store
                    // exists when each cell captures it (cell → `ctx.parameter`).
                    #contract_monitors_call #declared_params_call #param_services_call
                    #( #register_calls )*
                    #lifecycle_call
                    #hosted_spin_call
                    ::core::result::Result::Ok(())
                }
            };
            // Issue 0048 cause 1 — `run_with_deploy{,_sized}` applies the
            // deploy-metadata overlay (locator / ip / gateway / domain) to the
            // board's boot config. The default trait bodies ignore the overlay +
            // sizing and forward to `run`, so hosted / framework boards are
            // byte-identical; the FreeRTOS / bare-metal boards override
            // `run_with_deploy`, and the posix board overrides
            // `run_with_deploy_sized` (phase-271, issue 0110) to open at the
            // entry's declared `max_callbacks`.
            match exec_sizing {
                EntrySizing::Declared(max_cbs, max_sc) => quote! {
                    <#board_path as ::nros::__macro_support::nros_platform::BoardEntry>::run_with_deploy_sized(
                        &#deploy_overlay_ts,
                        #max_cbs,
                        #max_sc,
                        #setup_closure,
                    )
                },
                // Issue 0257 — a DERIVED size must never SHRINK the table below
                // the build-time default (a workspace that already raised
                // `NROS_EXECUTOR_MAX_CBS` keeps its value), hence the max.
                EntrySizing::Derived(max_cbs) => quote! {
                    <#board_path as ::nros::__macro_support::nros_platform::BoardEntry>::run_with_deploy_sized(
                        &#deploy_overlay_ts,
                        {
                            const DERIVED: usize = #max_cbs;
                            const BUILD_DEFAULT: usize =
                                ::nros::__macro_support::EXECUTOR_MAX_CBS;
                            if DERIVED > BUILD_DEFAULT { DERIVED } else { BUILD_DEFAULT }
                        },
                        0usize,
                        #setup_closure,
                    )
                },
                EntrySizing::BuildDefault => quote! {
                    <#board_path as ::nros::__macro_support::nros_platform::BoardEntry>::run_with_deploy(
                        &#deploy_overlay_ts,
                        #setup_closure,
                    )
                },
            }
        }
    };

    // Phase 216 final wave — Node-pkg registration for the framework
    // target (RTIC). The OwnedSpin branch keeps its
    // existing `<pkg>::register(runtime)?;` flow inside the
    // `BoardEntry::run` closure; the RTIC branch instead emits one
    // `<pkg>::register(&mut RuntimeCtx)` call per Node pkg into the
    // generated `#[init]` body (`framework_register_entity_calls` below;
    // a `<pkg>::register_dispatch` splice preceded it, and went with the
    // Embassy branch that last emitted it, issue 2134).
    //
    // Source of truth: `[package.metadata.nros.entry] node_pkgs =
    // ["pkg_a", "pkg_b"]` in the Entry pkg's `Cargo.toml`. When the
    // key is absent we fall back to the Entry pkg's own name with a
    // conventional `_entry` suffix stripped — the self-contained shape
    // (issue 0100), where the entry's own `lib.rs` holds the node, and
    // the shape where a Node pkg `foo_pkg` has a sibling `foo_pkg_entry`.
    // Issue 1289: every in-tree RTIC entry is the self-contained shape, so
    // none declares `node_pkgs` — each spelled exactly this fallback's
    // answer. The key stays for an entry registering OTHER packages.
    let framework_node_pkg_idents: Vec<Ident> = match framework {
        // OwnedSpin (incl. NuttX) + Zephyr both register via the
        // launch-resolved `register_calls` (the `RuntimeCtx`-based
        // `<pkg>::register` flow); only RTIC lists its node packages here.
        Framework::OwnedSpin | Framework::Zephyr => Vec::new(),
        // phase-535 W6 — a launch-addressed RTIC entry (a workspace image)
        // registers the launch's node set, like every other framework; see
        // `rtic_register_tokens`. The list below is the leaf's.
        Framework::Rtic if args.model.is_some() => Vec::new(),
        Framework::Rtic => {
            let cargo_toml = manifest_dir.join("Cargo.toml");
            let from_metadata = read_entry_node_pkgs(&cargo_toml).map_err(|e| {
                syn::Error::new(
                    Span::call_site(),
                    format!(
                        "nros::main!: failed to read `[package.metadata.nros.entry] node_pkgs` \
                         from `{}`: {e}",
                        cargo_toml.display()
                    ),
                )
            })?;
            let names: Vec<String> = match from_metadata {
                Some(v) => v,
                None => {
                    // Self-bringup fallback: strip `_entry` suffix
                    // from the Entry pkg's own name.
                    let pkg_name = entry_env("CARGO_PKG_NAME")
                        .and_then(|v| v.into_string().ok())
                        .ok_or_else(|| {
                            syn::Error::new(
                                Span::call_site(),
                                "nros::main!: CARGO_PKG_NAME not set",
                            )
                        })?;
                    let stripped = pkg_name
                        .strip_suffix("_entry")
                        .or_else(|| pkg_name.strip_suffix("-entry"))
                        .unwrap_or(&pkg_name);
                    vec![stripped.to_string()]
                }
            };
            names
                .into_iter()
                .map(|n| Ident::new(&pkg_to_crate_ident(&n), Span::call_site()))
                .collect()
        }
    };
    // Phase 289 (#178) — Rtic entity registration, through the same
    // owned-spin `<pkg>::register(&mut RuntimeCtx)` seam every other board
    // uses (`install_node_typed`: entities + tick registry + the component
    // table `dispatch_callback` scans). The phase-216 ~~`register_dispatch`~~
    // wiring it replaced created no entities, and its executor slot registry
    // was retired with it (issue 2161).
    let framework_register_entity_calls: Vec<proc_macro2::TokenStream> = framework_node_pkg_idents
        .iter()
        .map(|ident| {
            quote! {
                ::#ident::register(&mut __nros_rt)
                    .expect("nros::main!: Node register failed on the RTIC entry");
            }
        })
        .collect();
    let rtic_register_ts = rtic_register_tokens(
        args.model.is_some(),
        &register_calls,
        &framework_register_entity_calls,
    );

    // Phase 216.B.3 — framework-dispatched emit body. `OwnedSpin`
    // keeps the long-standing `fn __nros_entry_run + fn main` shape
    // (BoardEntry::run owns the spin loop). `Rtic` emits a
    // `#[rtic::app(...)]` skeleton that delegates to
    // `RticBoardEntry::init_hardware` from the framework-generated
    // `#[init]` body.
    // issue 0128 (half 2) — the Zephyr arm's spin-or-sched-tasks tail. Multi-sched-task
    // systems route through `ZephyrBoard::run_sched_tasks` (one k_thread per sched task
    // over the one shared session, RFC-0015 Model 1); single-sched-task keeps the
    // plain register+spin scaffold, byte-identical to pre-#128-half-2.
    let zephyr_body_tail: proc_macro2::TokenStream = match multi_sched_task {
        Some(table) => {
            let sched_tasks_ts = sched_task_specs_tokens(table, &node_namespaces);
            let sched_task_backing_ts = sched_task_executor_backing_tokens(table);
            // issue 1232 — a declared sched task stack reaches its k_thread: the
            // entry owns the stack, sized from `stack_bytes`. The Zephyr arm is
            // Zephyr whatever the deploy key spells, so the family is fixed.
            let task_memory_ts =
                sched_task_memory_tokens(table, Some(nros_entry_lower::BoardFamily::Zephyr))
                    .unwrap_or_else(|| quote! { &[] });
            quote! {
                return ::nros_board_zephyr::ZephyrBoard::run_sched_tasks_with_task_memory(
                    &config,
                    #sched_tasks_ts,
                    // issue 1571 — the spawned sched tasks' executor backing, `.bss`.
                    #sched_task_backing_ts,
                    #task_memory_ts,
                    |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
                        -> ::core::result::Result<
                            (),
                            ::nros::__macro_support::nros_platform::RuntimeError,
                        >
                    {
                        // Same per-sched-task closure sequence as the OwnedSpin
                        // multi-sched-task path: param services BEFORE the node
                        // registers (the store must exist when each cell
                        // captures it), lifecycle AFTER; the board sets each
                        // sched task's `active_groups` filter and owns the spin.
                        #contract_monitors_call #declared_params_call #param_services_call
                        #( #sched_task_register_calls )*
                        #lifecycle_call
                        ::core::result::Result::Ok(())
                    },
                );
            }
        }
        None => quote! {
            let executor = match ::nros::Executor::open(&config) {
                ::core::result::Result::Ok(executor) => executor,
                ::core::result::Result::Err(e) => {
                    ::log::error!("nros: zephyr entry — executor open failed: {:?}", e);
                    return ::core::result::Result::Err(
                        ::nros::__macro_support::nros_platform::RuntimeError::Spin,
                    );
                }
            };
            let mut node_runtime = ::nros::__macro::ExecutorNodeRuntime::from_executor(executor);
            let mut ctx = ::nros::__macro_support::nros_platform::RuntimeCtx::with_runtime(
                &mut node_runtime,
            );
            let runtime = &mut ctx;
            // Issue 0128 — OwnedSpin parity for the capability emits. Param
            // services BEFORE the node registers (the store must exist when
            // each cell captures it — W4c), lifecycle AFTER (the executor is
            // built, the nodes are installed). Both are inert token streams
            // when system.toml doesn't declare them, and no-ops without the
            // `nros/param-services` / `nros/lifecycle-services` features, so
            // plain pub/sub Zephyr entries are byte-identical to pre-#128.
            #contract_monitors_call #declared_params_call #param_services_call
            #( #register_calls )*
            #lifecycle_call
            ::log::info!(
                "nros: zephyr workspace entry up ({} nodes)",
                #num_register_calls
            );
            // RFC-0141 D1 — the wall clock resolves after every node has
            // registered and before the first spin, the same point as the C
            // and C++ single-executor entries: nothing is stamped yet, and a
            // zenoh-hlc source has every subscription to hear on. Then the
            // timing restarts, so the resolution's wait is owed to no timer.
            {
                unsafe extern "C" {
                    fn nros_clock_resolve_configured();
                }
                // SAFETY: the Zephyr module's shim, linked into every Zephyr
                // image; no arguments, called once, before any spin.
                unsafe { nros_clock_resolve_configured() };
            }
            runtime.runtime.restart_timing();

            // Forever-spin: native_sim is `no_std`, so the OwnedSpin
            // `NROS_ENTRY_*` bounded path (which needs `std::time`) does
            // not apply. The runtime drives the launch node set (the
            // talker's timer publishes); the workspace E2E observes
            // delivery from an external listener and stops the process.
            loop {
                // phase-521 W6 (RFC-0113 D2) — the runtime's entry budget.
                let budget = runtime.runtime.entry_spin_budget_ms();
                let _ = runtime.runtime.spin_once(budget);
            }
        },
    };

    // GitHub #7640 — the start/stop entry shape (RFC-0032 §3, beside Zephyr's
    // `rust_main`): the host process owns `main`, its exit and its signals, so
    // the image exports a start and a stop instead. nano-ros keeps Shape A
    // (RFC-0113 D1): `StartStopBoardEntry::start` runs the board's sched-task
    // lifecycle body on threads it spawns, every sched task at its own
    // priority, so a single-sched-task image goes through the same table (its
    // one synthesized task). The setup closure is the register-only one the
    // sched-task runner takes; the board owns every spin.
    let start_stop_body_ts: proc_macro2::TokenStream = if start_stop {
        let sched_tasks_ts = match resolved_sched_tasks.as_ref() {
            Some(table) => sched_task_specs_tokens(table, &node_namespaces),
            None => quote! {
                &[::nros::__macro_support::nros_platform::SchedTaskSpec {
                    name: "default",
                    groups: &[],
                    priority: 0,
                    stack_bytes: 0,
                    // No cadence: the image declared none, so the task wakes
                    // only for its data and deadlines, as the `main` shape's
                    // single executor does (not the 1 ms default, #7648).
                    spin_period_us: 0,
                    core: None,
                    preempt_threshold: None,
                    time_slice_us: None,
                    class: None,
                    period_us: None,
                    budget_us: None,
                    deadline_us: None,
                    deadline_policy: None,
                }]
            },
        };
        quote! {
            type __NrosRunning = <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::Running;

            fn __nros_entry_start() -> ::core::result::Result<
                __NrosRunning,
                ::nros::__macro_support::nros_platform::StartError<
                    ::nros::__macro_support::nros_platform::RuntimeError,
                >,
            > {
                // The image's declared pre-boot step and its own backend
                // registration, as in the `main` shape, before the board opens
                // the session.
                (|| -> ::core::result::Result<
                    (),
                    ::nros::__macro_support::nros_platform::RuntimeError,
                > {
                    #before_boot_call
                    #image_registration_ts
                    ::core::result::Result::Ok(())
                })()
                .map_err(::nros::__macro_support::nros_platform::StartError::Setup)?;
                <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::start(
                    &#deploy_overlay_ts,
                    #sched_tasks_ts,
                    |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
                        -> ::core::result::Result<
                            (),
                            ::nros::__macro_support::nros_platform::RuntimeError,
                        >
                    {
                        // Register-only: the board sets each sched task's
                        // `active_groups` filter and owns the spin loop.
                        #contract_monitors_call #declared_params_call #param_services_call
                        #( #sched_task_register_calls )*
                        #lifecycle_call
                        ::core::result::Result::Ok(())
                    },
                )
            }

            /// The running image, between `nros_app_start` and `nros_app_stop`:
            /// one start per process, and a stop with nothing running is a
            /// no-op (`RunningSlot`'s rules).
            static __NROS_APP: ::nros::__macro_support::nros_platform::RunningSlot<__NrosRunning> =
                ::nros::__macro_support::nros_platform::RunningSlot::new();

            /// Start the image: spawn its sched-task threads and return once
            /// every one is running. `0` on success; `APP_START_FAILED` when
            /// the image did not start (the reason is printed; nothing is left
            /// running); `APP_ALREADY_STARTED` when this process already
            /// started it once.
            #[unsafe(no_mangle)]
            pub extern "C" fn nros_app_start() -> ::core::ffi::c_int {
                if !__NROS_APP.claim() {
                    return ::nros::__macro_support::nros_platform::APP_ALREADY_STARTED;
                }
                // A panic never crosses the host's C ABI: the board catches
                // and reports it, and the start counts as failed.
                let rc = <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::catch_panic(|| {
                    match __nros_entry_start() {
                        ::core::result::Result::Ok(running) => match __NROS_APP.put(running) {
                            ::core::result::Result::Ok(()) => 0,
                            ::core::result::Result::Err(running) => {
                                <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::stop(running);
                                ::nros::__macro_support::nros_platform::APP_START_FAILED
                            }
                        },
                        ::core::result::Result::Err(e) => {
                            <#board_path as ::nros::__macro_support::nros_platform::BoardPrint>::println(
                                format_args!("nros: nros_app_start failed: {e:?}"),
                            );
                            ::nros::__macro_support::nros_platform::APP_START_FAILED
                        }
                    }
                });
                match rc {
                    ::core::option::Option::Some(0) => 0,
                    _ => {
                        __NROS_APP.fail();
                        ::nros::__macro_support::nros_platform::APP_START_FAILED
                    }
                }
            }

            // The exports are the shape's ABI (`nros/app_start_stop.h`): held
            // to the one Rust statement of their signatures.
            const _: ::nros::__macro_support::nros_platform::AppStartFn = nros_app_start;
            const _: ::nros::__macro_support::nros_platform::AppStopFn = nros_app_stop;

            /// Stop the image: signal its sched tasks, join their threads and
            /// close the session. A no-op when it is not running (never
            /// started, failed to start, still starting, or already stopped).
            #[unsafe(no_mangle)]
            pub extern "C" fn nros_app_stop() {
                if let ::core::option::Option::Some(running) = __NROS_APP.take() {
                    // A panic while stopping is reported, never unwound into
                    // the host.
                    let _ = <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::catch_panic(
                        || <#board_path as ::nros::__macro_support::nros_platform::StartStopBoardEntry>::stop(running),
                    );
                }
            }
        }
    } else {
        quote! {}
    };

    let body_ts: proc_macro2::TokenStream = match framework {
        Framework::OwnedSpin => quote! {
            // Phase 213.C follow-up — emit two cfg-gated entry shapes so
            // hosted (POSIX), C-runtime (NuttX / threadx-linux) and embedded
            // (FreeRTOS / bare-metal `target_os = "none"`) targets resolve
            // a working `main`. The shared body is factored into a private
            // `__nros_entry_run` returning `Result` so neither arm
            // duplicates the closure logic.
            fn __nros_entry_run() -> ::core::result::Result<
                (),
                ::nros::__macro_support::nros_platform::RuntimeError,
            > {
                // RFC-0065 D5 amendment — the image's declared pre-boot step,
                // before the board does anything.
                #before_boot_call
                // Phase 244.D1 — custom-transport install seam. Install a
                // board custom transport (e.g. the XRCE-over-UART vtable)
                // selected by `deploy.transport`, BEFORE the RMW registers.
                // XRCE's `set_custom_transport_ops` must precede `register`.
                // The default `setup_transport` is a no-op so boards with a
                // built-in transport are byte-identical. This call is always
                // emitted (it is not dead code): see `BoardEntry::setup_transport`
                // for the design rationale and the current override in
                // `nros-board-mps2-an385` (`xrce-transport` feature).
                #[cfg(target_os = "none")]
                <#board_path as ::nros::__macro_support::nros_platform::BoardEntry>::setup_transport(
                    &#deploy_overlay_ts,
                );
                // RFC-0071 D15 — a backend the board crate does not link is
                // registered here, by the image: after `before_boot` and
                // `setup_transport` (whatever installs a transport the backend
                // reads at `register`), before the board opens the executor.
                // Empty unless the image links such a backend.
                #image_registration_ts
                // Phase 249 P1 — the RMW backend register is OWNED BY THE BOARD
                // (Phase 248 C5a: each board's boot path calls its linked
                // `nros_rmw_<x>::register()`, gated on the board's `rmw-<x>` feature),
                // ordered after `setup_transport` inside the board's `run`. The former
                // `#[cfg(target_os="none")] ::nros::__register_linked_rmw()` emit here
                // was a no-op vestige of the retired linkme-walk path — removed.
                #entry_call
            }

            // issue 1381 — the hosted spin helpers and the hosted `fn main()`,
            // emitted ONLY for a board whose entry links `std`. Everything in
            // this token stream names `std::`, and a `#![no_std]` entry has no
            // `std` in its crate root whatever it is compiled FOR.
            #hosted_std_scaffold_ts

            // phase-359 W7 — NuttX takes the C-ABI `main`, not libstd's.
            //
            // NuttX is POSIX-shaped, so this used to fall into the hosted arm
            // below and libstd's `lang_start` wrapped the Rust `main`. The
            // family is `no_std` now, which removes `lang_start`, so the entry
            // symbol NuttX's task dispatch calls has to be emitted directly —
            // the same shape the `target_os = "none"` C-runtime boards
            // (FreeRTOS) already use, for the same reason: a C
            // runtime calls `main`, and nothing is left to wrap it.
            //
            // The status mapping matches what `lang_start` did with a
            // `Result`-returning main: `Ok` -> 0, `Err` -> 1. Entry leaves on
            // this target carry `#![no_std]` + `#![no_main]`, as the other
            // C-runtime families' leaves do.
            //
            // The `(argc, argv)` signature is not decoration: the board's
            // `nros_nuttx_entry` (nros-board-nuttx-qemu `entry.rs`) declares
            // `fn main(argc: i32, argv: *const *const c_char) -> i32` and calls
            // it with both. Ignoring them would work by accident on these ABIs
            // — the caller passes them in registers the callee may leave alone
            // — but the definition should match the declaration that already
            // exists rather than rely on that.
            //
            // issue 1759 — WHICH targets take this arm is a BOARD fact, not a
            // `target_os` one. See [`c_runtime_main_cfg`].
            #c_runtime_main_cfg
            #[unsafe(no_mangle)]
            pub extern "C" fn main(
                _argc: i32,
                _argv: *const *const ::core::ffi::c_char,
            ) -> i32 {
                match __nros_entry_run() {
                    ::core::result::Result::Ok(()) => 0,
                    ::core::result::Result::Err(_) => 1,
                }
            }

            // Phase 244.D1 — `target_os = "none"` entry: `extern "C" fn main`
            // for C-runtime boards (FreeRTOS), or a
            // `#[cortex_m_rt::entry]` reset for pure bare-metal Cortex-M.
            #none_entry_ts
        },
        // Phase 225.P — Zephyr framework. The RTOS owns boot + the C
        // `main`; the Rust staticlib exports `rust_main`, which
        // `zephyr-lang-rust`'s `rust_cargo_application()` invokes after
        // kernel + net init. There is NO `BoardEntry::run` and NO Rust
        // `fn main` (Zephyr forbids it). The launch file remains the
        // single source of truth for the node set: `register_calls`
        // registers each launch-named Node pkg, identical to the
        // native/freertos OwnedSpin shape — only the boot/spin scaffold
        // differs. Generalises the single-node
        // `nros::zephyr_component_main!` body to N launch-named nodes.
        Framework::Zephyr => quote! {
            // `rust_main` is the only entry symbol Zephyr links (the RTOS
            // owns boot + the C `main`). native_sim builds for
            // `x86_64-unknown-none` — a `no_std` target — so `std` is
            // unavailable; observability goes through the `log` facade,
            // routed to Zephyr's logger. Errors can't cross the C ABI, so
            // they are logged and the `Result` is dropped here.
            #[unsafe(no_mangle)]
            pub extern "C" fn rust_main() {
                // issue 1123 — publish an `nros_log` sink list, the sibling of
                // the `log` bridge below. That one serves the `log` FACADE (what
                // an example body and the `::log::error!`s below write); this one
                // serves `nros_log` (what the FRAMEWORK writes — nros-node's
                // executor, nros-rmw-zenoh's session/pool diagnostics,
                // nros-rmw-cffi). Without it `dispatch_to_sinks` finds a null
                // list and HOLDS each record in the bounded `nros_log::early`
                // ring forever: issue 0710 removed the implicit platform
                // fallback on purpose, and a pure-Rust Zephyr image has no
                // `libnros_c.a` (issue 0163) to run `rclc_log_emit`'s lazy
                // `ensure_default_sinks()`. `nros-board-zephyr` covers only
                // `run_sched_tasks`, so a single-sched-task image reached no funnel at all.
                //
                // Reached through `nros_platform` (which re-exports
                // `nros_platform_cffi::log`) because that is the crate the
                // generated Entry manifest already declares; giving the entry a
                // `nros-platform-cffi` dep of its own is the link-time
                // requirement issue 0710 rejected.
                //
                // Ordered FIRST so `init`'s drain of the early ring reaches a
                // live writer — the Zephyr port defines `nros_platform_log_write`
                // unconditionally, so there is no `None`-writer window like the
                // one issue 1048 found on esp32.
                ::nros_platform::log::init_default();
                // issue 1324 — the `log` facade into the same sinks. This was
                // `::zephyr::set_logger()`, whose full-`CONFIG_LOG` arm exists
                // only under `CONFIG_RUST_ALLOC` — the second heap this image
                // no longer links.
                ::nros_platform::log::install_log_crate_bridge();
                // issue 0460 — this was `let _ = __nros_zephyr_entry_run();`,
                // which is the silent early-return this project bans at
                // runtime. The comment above already SAID errors are "logged
                // and the Result dropped"; only the dropping was implemented.
                //
                // A successful entry never returns (it spins forever), so ANY
                // return is a failure. Returning quietly leaves Zephyr's main
                // thread terminated and only kernel threads alive, so the image
                // idles to the test's timeout having printed nothing after
                // "Network ready" — three entry_matrix cells (zephyr/rust
                // params, qos, lifecycle) presented exactly that way, and the
                // absence of any application thread in a gdb dump is what
                // finally identified it.
                if let Err(e) = __nros_zephyr_entry_run() {
                    ::log::error!("nros: zephyr entry FAILED: {:?}", e);
                    ::core::panic!("nros: zephyr entry failed: {:?}", e);
                }
                ::log::error!(
                    "nros: zephyr entry RETURNED without error — the spin loop \
                     exited, which a running entry never does"
                );
                ::core::panic!("nros: zephyr entry returned unexpectedly");
            }

            fn __nros_zephyr_entry_run() -> ::core::result::Result<
                (),
                ::nros::__macro_support::nros_platform::RuntimeError,
            > {
                // RFC-0065 D5 amendment — the declared pre-boot step. After
                // the log sinks (`rust_main` set them up), before the network.
                #before_boot_call
                // Carrier / link-up gate. Use the `nros_platform::zephyr::
                // wait_network` C-symbol wrapper (Phase 248 C7 step 1 — relocated
                // from `nros::platform::zephyr`) — it exposes a real linkable
                // symbol. (`ZephyrBoard::wait_link_up` calls Zephyr's
                // `net_if_is_up` / `k_msleep`, which are `static inline` header
                // functions with no link symbol, so the native_sim final link
                // fails with undefined references.)
                let _ = ::nros_platform::zephyr::wait_network(2000);

                // Issue 0129 (RFC-0031 C5b amendment) — explicit backend register.
                // Zephyr has no BoardEntry boot path to own it (the C5a home) and
                // `.init_array` ctors are compiled out on `target_os = "none"`, so
                // the codegen emits the register from the entry's own backend dep
                // (`rmw-<x> = ["dep:nros-rmw-<x>"]`). Without it the CFFI registry
                // is empty and `Executor::open` fails Transport(ConnectionFailed).
                #zephyr_rmw_register_ts

                // RFC-0109 D8 — the Zephyr arm opens its session itself, so the
                // baked session properties are installed here too.
                #session_props_install_ts

                // Phase 249 P1 — RMW register is board-owned (Phase 248 C5a); the
                // backend-agnostic `nros` crate cannot register (no backend dep), so
                // the former no-op ~~`::nros::__register_linked_rmw()`~~ emit is removed.

                // Open the executor + wrap it in the dispatch runtime, then
                // register each launch-named Node pkg through a `RuntimeCtx`
                // — exactly the `<pkg>::register(runtime)?` flow the native
                // entry uses, so the launch file stays the single source of
                // truth.
                // phase-427 W9 — the baked identity has ONE source,
                // `nros::Context::baked()`, which `default_from_env()` resolves
                // to on this `no_std` target (the hosted `from_env()` is
                // unavailable). This arm used to read `option_env!("NROS_LOCATOR")`
                // itself — and had lost the `NROS_DOMAIN_ID` half that
                // `nros::zephyr_component_main!` carried (issue 0161's class),
                // so a workspace Zephyr entry ran domain 0 whatever Kconfig
                // said. Kconfig reaches `nros`'s own build through
                // `nros_zephyr_build::bake_nros_config()` in its `build.rs`
                // (`CONFIG_NROS_LOCATOR` / `CONFIG_NROS_DOMAIN_ID`), the
                // same channel the entry's `build.rs` uses for itself, so
                // Kconfig stays the single source of truth for both languages.
                //
                // #166 / phase-286 W1 — native_sim test parallelism. The test
                // harness launches the image with `-testargs --nros-locator=<loc>`
                // and starts a per-test zenohd on that ephemeral port; preferring
                // it over the compile-time bake lets every test dial a DISTINCT
                // router, retiring the shared-baked-port serialization of the
                // ws-entry lane. Provided by `nros-platform-zephyr` (argv-backed,
                // process lifetime); returns NULL on real embedded → the bake
                // stands. The hook is an `extern "C"` only a Zephyr image
                // defines, so it is resolved HERE and handed to the context.
                // Mirrors `nros::zephyr_component_main!`.
                unsafe extern "C" {
                    fn nros_runtime_locator_override() -> *const ::core::ffi::c_char;
                }
                let runtime_locator: ::core::option::Option<&str> = {
                    let p = unsafe { nros_runtime_locator_override() };
                    if p.is_null() {
                        ::core::option::Option::None
                    } else {
                        unsafe { ::core::ffi::CStr::from_ptr(p) }.to_str().ok()
                    }
                };
                let ctx = match ::nros::Context::default_from_env() {
                    ::core::result::Result::Ok(ctx) => ctx.with_locator_override(runtime_locator),
                    ::core::result::Result::Err(e) => {
                        ::core::panic!("nros: zephyr entry: baked Context is invalid: {:?}", e)
                    }
                };
                let config = ctx.config(::core::env!("CARGO_PKG_NAME"));
                #zephyr_rmw_selector_ts
                // issue 0128 (half 2) — spin-or-sched-tasks tail: multi-sched-task
                // systems route through `ZephyrBoard::run_sched_tasks`; single-sched-task
                // keeps the plain single-executor register+spin body.
                #zephyr_body_tail
            }
        },
        Framework::Rtic => {
            let deploy = deploy_for_framework.as_deref().ok_or_else(|| {
                syn::Error::new(
                    Span::call_site(),
                    "nros::main!: RTIC framework requires a board read from the leaf \
                     (`[image.<id>] board` in `system.toml`)",
                )
            })?;
            let rtic_spec = board_type
                .as_deref()
                .and_then(rtic_board_spec_for)
                .ok_or_else(|| {
                    syn::Error::new(
                        Span::call_site(),
                        format!(
                            "nros::main!: board `{deploy}` boots RTIC, but its RTIC board type \
                             (`{}`) has no RTIC board spec",
                            board_type.as_deref().unwrap_or("none")
                        ),
                    )
                })?;
            let rtic_device = rtic_spec.device_path;
            let rtic_dispatchers = rtic_spec.dispatchers;
            let rtic_consumer = rtic_spec.dispatch_consumer_path;
            // phase-562 W10 -- a multi-level image's levels, one RTIC software
            // task each; the hardware tasks (tick, RX, level wake) sit one
            // priority above the most urgent level. A single-level image keeps
            // the run task at 1 and the hardware tasks at 2, as before.
            let rtic_plan = match multi_sched_task {
                Some(table) => Some(rtic_level_plan(
                    table,
                    &node_namespaces,
                    rtic_dispatchers.len(),
                    rtic_spec.level_wake_irq.is_some(),
                    rtic_spec.nvic_prio_bits,
                    deploy,
                )?),
                None => None,
            };
            let rtic_hw_priority_n: u8 = rtic_plan.as_ref().map_or(2, |p| p.top + 1);
            // RTIC's `priority = N` takes an UNSUFFIXED literal.
            let rtic_hw_priority = proc_macro2::Literal::u8_unsuffixed(rtic_hw_priority_n);
            let rtic_dispatcher_names: Vec<String> =
                rtic_dispatchers.iter().map(|d| d.to_string()).collect();
            let (rtic_level_items_ts, rtic_level_tasks_ts, rtic_run_body_ts) = match &rtic_plan {
                Some(plan) => rtic_multi_level_tokens(
                    plan,
                    rtic_spec.level_wake_irq.as_ref(),
                    rtic_hw_priority_n,
                    &sched_task_register_calls,
                    &rtic_consumer,
                ),
                None => (
                    quote! {},
                    quote! {},
                    rtic_single_level_run_body(&rtic_register_ts, &rtic_consumer),
                ),
            };
            // Phase 289 (#178) — optional periodic-tick hardware task. The
            // `binds` route wires the handler through RTIC's real vector
            // table (the same mechanism the dispatchers use) — a board-crate
            // `#[exception] SysTick` does NOT get wired (verified in #178).
            let rtic_tick_ts: proc_macro2::TokenStream = match rtic_spec.tick_irq {
                Some(tick_irq) => quote! {
                    /// Phase 289 — periodic tick. Priority 2 so it PREEMPTS
                    /// the priority-1 `__nros_run` task: its whole job is
                    /// waking the `wfi` inside that task's connect/poll
                    /// busy-waits. The board acknowledges the IRQ in
                    /// `on_tick` (an unacknowledged flag is an IRQ storm).
                    #[task(binds = #tick_irq, priority = #rtic_hw_priority)]
                    fn __nros_tick(_cx: __nros_tick::Context) {
                        <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::on_tick();
                    }
                },
                None => quote! {},
            };
            // phase-521 W6 (RFC-0113 D4) — the link's receive interrupt as an
            // RTIC hardware task. Priority 2 so it preempts the priority-1 run
            // task; its interrupt is what ends that task's park.
            let rtic_rx_ts: proc_macro2::TokenStream = match rtic_spec.rx_irq {
                Some(rx_irq) => quote! {
                    #[task(binds = #rx_irq, priority = #rtic_hw_priority)]
                    fn __nros_rx(_cx: __nros_rx::Context) {
                        <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::on_rx_irq();
                    }
                },
                None => quote! {},
            };

            // Phase 216.B.3 SKELETON — `#[rtic::app(...)]` module that
            // delegates boot to `RticBoardEntry::init_hardware`. The
            // full body (the `__nros_spin` + `__nros_dispatch` software
            // tasks + per-Node register/spawn wiring) lands in a
            // 216.B.3 follow-up. Today's emit only needs to compile so
            // the route through `try_framework_for(deploy, ..)` is observable
            // — runtime use surfaces the board crate's `todo!()` in
            // `init_hardware` (intentional).
            //
            // Phase 216.B.4 adds the `custom_tasks = [...]` splice:
            // each user-listed ident `f` becomes a thin `#[task]`
            // trampoline that awaits `super::<f>_impl(cx).await`. The
            // user supplies the impl fn (and its `Context` type-alias
            // arg — RTIC generates `<f>::Context` from the task ident)
            // outside the macro; the macro just declares the task.
            //
            // Hardcoded `dispatchers = [UARTRX0, UARTTX0]` matches
            // `RticMps2An385::DISPATCHERS`. A follow-up reads the const
            // from the board crate at macro-expansion time (requires a
            // build-graph fs round-trip we want to defer).
            //
            // The `#![no_std]`/`#![no_main]` inner attrs are NOT emitted
            // here — the Entry pkg's `main.rs` already declares those
            // at file scope (see the talker-rtic example). Emitting
            // them inside the macro would double-declare.
            let custom_task_items: Vec<proc_macro2::TokenStream> = args
                .custom_tasks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|f| {
                    // Sibling impl fn name: `<f>_impl`. Defined at
                    // module scope outside the `mod __nros_app` body
                    // by the user — the trampoline reaches it via
                    // `super::<f>_impl`.
                    let impl_ident = Ident::new(&format!("{}_impl", f), f.span());
                    quote! {
                        #[task(priority = 1)]
                        async fn #f(cx: #f::Context) {
                            super::#impl_ident(cx).await;
                        }
                    }
                })
                .collect();

            quote! {
                use #board_path as __NrosBoard;

                // phase-562 W10 -- the dispatcher list above restates the
                // board's; this keeps the copy honest.
                const _: () = ::core::assert!(
                    ::nros::__macro_support::nros_platform::rtic_dispatchers_agree(
                        &[#( #rtic_dispatcher_names ),*],
                        <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::DISPATCHERS,
                    ),
                    "nros::main!: the RTIC dispatcher list nros-macros carries for this board \
                     disagrees with the board's `RticBoardEntry::DISPATCHERS`; update the \
                     macro's `rtic_board_spec_for`",
                );

                #rtic_level_items_ts

                #[::rtic::app(
                    device = #rtic_device,
                    dispatchers = [#( #rtic_dispatchers ),*]
                )]
                mod __nros_app {
                    use super::*;

                    // rtic 2.3.0 asserts `Send` on late `#[local]` resources
                    // (initialized in `#[init]`, claimed by a task at a
                    // different priority). The `rmw-cffi` `Executor<'static>`
                    // holds a raw `*mut CffiSession`, so it is `!Send`. These
                    // RTIC boards are single-core cortex-m built with
                    // `critical-section-single-core`: the executor/runtime
                    // never cross cores, so the `Send` requirement is a
                    // structural formality. Wrap the resources in a cell that
                    // is unconditionally `Send` to satisfy the bound.
                    struct __NrosLocalCell<T>(T);
                    // SAFETY: single-core cortex-m — no other core can observe
                    // this value; RTIC serializes access via priority ceilings.
                    unsafe impl<T> ::core::marker::Send for __NrosLocalCell<T> {}

                    #[shared]
                    struct Shared {}

                    /// Phase 216.B.3 follow-up — stashes the
                    /// `(Executor, Runtime)` pair returned by
                    /// `RticBoardEntry::init_hardware` so the
                    /// `__nros_spin` / `__nros_dispatch` software
                    /// tasks can take ownership through the RTIC
                    /// `local = [<field>]` attribute. The assoc-type
                    /// projection keeps the macro emit board-agnostic
                    /// — every `RticBoardEntry` impl picks its own
                    /// concrete `Executor` / `Runtime` types.
                    #[local]
                    struct Local {
                        // #178 — the executor's zenoh session open is a BLOCKING
                        // connect (smoltcp poll loop needs the timer + RX IRQ). RTIC
                        // runs `#[init]` with interrupts masked, so opening there
                        // deadlocks the handshake. Instead `#[init]` stashes the
                        // board's `Boot` carrier (hardware already up, no network
                        // I/O) and the `__nros_run` task opens the executor on its
                        // first poll — after `init` returns and interrupts unmask.
                        // `Option` so the task can move the `Boot` out of `#[local]`.
                        boot: __NrosLocalCell<::core::option::Option<<__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::Boot>>,
                        runtime: __NrosLocalCell<<__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::Runtime>,
                    }

                    #[init]
                    fn init(cx: init::Context) -> (Shared, Local) {
                        // Phase 216.B.3 follow-up — board bring-up
                        // hands back the `(Executor, Runtime)` pair;
                        // we stash both into `Local` and spawn the two
                        // software tasks that will drive them. The
                        // `run_plan(&mut runtime)` per-Node
                        // register-dispatch-slot call still belongs to
                        // a separate follow-up (the trampoline
                        // registration story spans the macro +
                        // `nros::node!()` emit + the runtime trait
                        // surface).
                        // Phase 244.D1 — thread the `[deploy.<board>]` overlay
                        // into the RTIC `#[init]` so each Entry pkg pins its own
                        // ip / locator (the default impl ignores it, so boards
                        // without a baked net Config are unchanged).
                        //
                        // #178 — `init_hardware_with_deploy` now brings up the
                        // hardware and returns a `Boot` carrier WITHOUT opening the
                        // executor (no blocking network I/O here — interrupts are
                        // masked). The `__nros_run` task calls `open_executor(boot)`
                        // and registers each node once interrupts are live.
                        let (boot, runtime) =
                            <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::init_hardware_with_deploy(
                                cx.device,
                                cx.core,
                                &#deploy_overlay_ts,
                            );
                        // RFC-0071 D15 — a backend the board crate does not
                        // link, registered by the image after the board's
                        // bring-up and before `__nros_run` opens the executor.
                        // Empty unless the image links such a backend.
                        #image_registration_ts
                        __nros_run::spawn().unwrap();
                        (
                            Shared {},
                            Local {
                                boot: __NrosLocalCell(::core::option::Option::Some(boot)),
                                runtime: __NrosLocalCell(runtime),
                            },
                        )
                    }

                    /// RTIC run task — collapsed `__nros_spin` +
                    /// `__nros_dispatch` (Phase 216.B.3 follow-up).
                    ///
                    /// The earlier split-task shape had `__nros_spin`
                    /// own the `Executor` half and `__nros_dispatch`
                    /// own the `Runtime` half. RTIC `#[local]` fields
                    /// are claimed by a single task (the
                    /// `local = [<field>]` attribute is exclusive),
                    /// and the dispatch task needs the executor to
                    /// drive the per-Node trampolines that run inside
                    /// the executor's spin loop. Collapsing into one
                    /// task that owns both fields side-steps the
                    /// exclusivity rule and gives the spin / dequeue
                    /// loop a single coherent borrow.
                    ///
                    /// Body:
                    ///   1. Claim the board's SPSC consumer half via
                    ///      `take_dispatch_consumer()` (stashed by
                    ///      `RticBoardEntry::init_hardware`).
                    ///   2. Drive `executor.spin_once(small_dur)`
                    ///      — small budget so the dequeue loop runs
                    ///      between executor iterations.
                    ///   3. Drain whatever the SPSC has for this
                    ///      cycle. Today each dequeued envelope is
                    ///      dropped with a TODO: per-Node trampoline
                    ///      routing needs an `ExecutorNodeRuntime`-
                    ///      wrapped sink that the macro emit hasn't
                    ///      plumbed yet (the `dispatch_callback`
                    ///      entry on `ExecutorNodeRuntime` is wired
                    ///      separately; the trampoline registry that
                    ///      pairs `cb_id` → Node pkg is the next 216
                    ///      follow-up — likely via `linkme`).
                    ///
                    /// Splitting the tasks back apart once the
                    /// `ExecutorNodeRuntime` sink is plumbed (so the
                    /// spin task can run at lower priority than the
                    /// dispatch task) is a separate follow-up.
                    #[task(local = [boot, runtime], priority = 1)]
                    async fn __nros_run(cx: __nros_run::Context) {
                        // Phase 289 (#178 layer 2) — install the board's
                        // idle-yield hooks (e.g. `wfi` on the busy-wait
                        // sites) now that interrupts are unmasked and the
                        // tick IRQ is armed. MUST precede `open_executor`:
                        // the blocking connect below is the busy-wait the
                        // yield exists for.
                        <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::on_interrupts_live();
                        // #178 — open the executor HERE, not in `#[init]`.
                        // `Executor::open` performs the blocking zenoh-pico
                        // session open (a TCP connect driven by the smoltcp poll
                        // loop, which needs the timer tick + RX IRQ). This task
                        // runs after `#[init]` returns and interrupts are unmasked,
                        // so the handshake can complete; opening in `#[init]`
                        // (interrupts masked) deadlocks it.
                        let executor =
                            <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry>::open_executor(
                                cx.local.boot.0.take().expect("RTIC boot carrier already taken"),
                            );
                        #rtic_run_body_ts
                    }

                    // Phase 289 (#178) — periodic tick hardware task
                    // (empty when the board spec declares no tick_irq).
                    #rtic_tick_ts

                    // phase-521 W6 — the link's RX interrupt task.
                    #rtic_rx_ts

                    // phase-562 W10 — one software task per non-boot level, and
                    // the level wake (empty for a single-level image).
                    #rtic_level_tasks_ts

                    // Phase 216.B.4 — user-supplied `#[task]` trampolines.
                    // Each calls a sibling `<name>_impl` fn the user
                    // defines at module scope; signatures are kept
                    // simple to dodge cross-pkg type-alias plumbing.
                    #( #custom_task_items )*
                }
            }
        }
    };

    // phase-267 W1c/C4 — a `[[bridge]]` system is a cross-RMW gateway: the entry
    // `include_str!`s the `nros-bridge.toml` `nros sync` generated and runs the
    // data-driven `nros_bridge::run_from_config_str` (open_multi + a PubSubBridge
    // per `[[bridge]]` + spin/pump). Replaces the ordinary register/spin body. The
    // Entry pkg deps `nros-bridge` (config feature) + both RMW backends.
    if let Some(cfg_path) = &bridge_config_path {
        let cfg_lit = cfg_path.to_string_lossy();
        let cfg_lit = cfg_lit.as_ref();
        // Issue 0106 — explicitly `register()` each bridge RMW backend so the
        // linker can't dead-strip its self-register `.init_array` ctor. The
        // `run_from_config` body references no backend symbol, so without this
        // the backend is dropped and `open_multi` fails `Transport(
        // InvalidArgument)` (null vtable). Mirrors the board boot path's
        // `nros_rmw_<x>::register()` (Phase 248 C5a). Unknown rmw names map to
        // nothing (the data-driven config still drives the actual open).
        // RFC-0071 D11 (phase-506 W2, issue 1298) — both the backend calls and
        // the per-type staging are the selection package's macros, generated
        // from the descriptors: `__nros_register_type!` expands to the backend's
        // typed `register::<T>()` for a backend with `needs-type-descriptors`
        // and to nothing for any other.
        let _ = &bridge_rmws;
        let (register_calls, typed_register_calls): (
            Vec<proc_macro2::TokenStream>,
            Vec<proc_macro2::TokenStream>,
        ) = match registration_source(&manifest_dir) {
            // RFC-0071 D13 — one call shape: the macros are the generated
            // entry's own, or imported from an owned entry's adapter.
            Some(import) => (
                vec![quote! {
                    #import
                    __nros_register_backends!();
                }],
                read_register_types(cfg_path)
                    .into_iter()
                    .filter_map(|(rust_path, rmw)| {
                        syn::parse_str::<SynPath>(&rust_path)
                            .ok()
                            .map(|path| quote! { __nros_register_type!(#rmw, #path); })
                    })
                    .collect(),
            ),
            None => (
                vec![no_selection_error(
                    "this bridge entry's backend registration",
                )],
                Vec::new(),
            ),
        };
        let expanded = quote! {
            #( #tracked_consts )*
            fn main() -> ::core::result::Result<(), ::nros_bridge::ConfigError> {
                // issue 1123 (the class, not the reported Zephyr site) — a
                // `[[bridge]]` entry REPLACES the register/spin body, so it
                // reaches no board funnel and published no `nros_log` sink list
                // either. `nros-rmw-bridge`'s own diagnostics (`cffi.rs`, and
                // `run_from_config_str`'s forward-failure path) are `nros_log`
                // records — held in the bounded `nros_log::early` ring and never
                // seen. The generated Entry manifest always declares
                // `nros-platform` with the board's `platform-*` feature, so this
                // resolves for every board a bridge can deploy to.
                ::nros_platform::log::init_default();
                #( #register_calls )*
                #( #typed_register_calls )*
                // issue 1310 (and 1732's class) — the bridge loop ends on what
                // every other hosted funnel ends on: a guarded termination
                // signal, or a numeric `NROS_ENTRY_SPIN_MS` deadline. The bridge
                // crate has no platform layer to ask about the signal, so the
                // entry asks; the deadline it reads itself (no `std` here, 1381).
                ::nros::set_spin_stop_query(::nros_platform::termination::requested);
                ::nros_platform::termination::install_guard();
                ::nros_bridge::run_from_config_str_until(
                    ::core::include_str!(#cfg_lit),
                    &mut || ::nros_platform::termination::requested(),
                )
            }
        };
        return Ok(expanded);
    }

    // phase-366 W7.a / RFC-0077 — the image's ending, emitted from the entry
    // because the entry IS part of the final artifact and a dependency is not.
    //
    // Gated on the target NOT being a hosted one, rather than on
    // `target_os = "none"`. The narrow spelling looked right — it is what the
    // emitted `main` above uses — and is wrong here: NuttX builds
    // `armv7a-nuttx-eabihf`, whose `target_os` is `"nuttx"`, so a
    // `target_os = "none"` gate emits NOTHING for a `no_std` family that needs a
    // handler, which is issue 0617's `#[panic_handler] function required` from
    // the other direction. ESP-IDF (`target_os = "espidf"`) is the same shape.
    //
    // The question this gate is really asking is "does libstd already define the
    // lang item here?", and that is answered by the hosted list, which is short
    // and closed for this tree: native is Linux, and macOS is
    // a supported host for the native family.
    //
    // The *BSDs are on that list too, and were missing — the mirror of the bug
    // the paragraph above describes. `nros-platform-posix` is POSIX-clean and
    // the BSDs are a supported host family, but `target_os = "freebsd"` is not
    // "linux", "macos" or "windows", so this gate was TRUE there and emitted a
    // `#[panic_handler]` into a libstd image: `duplicate lang item panic_impl`,
    // for every `nros::main!()` entry, at the first line of the build. A list
    // spelled as an allowlist of hosted OSes only works if it actually lists
    // them.
    //
    // …unless this package also produces a `staticlib`, in which case the LIB
    // owns the item for BOTH artifacts and emitting here would be a duplicate.
    // Derived, so every image can write the same `panic = …` regardless of shape.
    //
    // issue 1759 — and the hosted list applies only to an entry that LINKS
    // `std`. It answers "does libstd define the lang item here?" by asking
    // about the TARGET, which is right exactly when the entry has `std`: a
    // `board-run` entry built for a hosted triple (`threadx-linux`,
    // `x86_64-unknown-linux-gnu`) is `#![no_std]` and links no libstd, so
    // nothing else provides the handler and the gate would leave the image
    // with none (`#[panic_handler] function required`). Such an entry takes
    // the policy unconditionally — the same board fact (`entry_links_std`)
    // that chooses its `main` arm.
    let lib_owns_panic = package_emits_staticlib(&manifest_dir.join("Cargo.toml"));
    let libstd_may_own_panic: proc_macro2::TokenStream = if entry_links_std {
        quote! {
            #[cfg(not(any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
                target_os = "dragonfly"
            )))]
        }
    } else {
        quote! {}
    };
    let panic_ts: proc_macro2::TokenStream = if lib_owns_panic {
        quote! {}
    } else {
        match args.panic {
            PanicPolicy::Platform => quote! {
                #libstd_may_own_panic
                ::nros::panic_to_platform!();
            },
            PanicPolicy::Halt => quote! {
                #libstd_may_own_panic
                ::nros::panic_halt!();
            },
            // `own` emits nothing — the image said it brings its own.
            PanicPolicy::Own => quote! {},
        }
    };

    // GitHub #7640 — the start/stop shape replaces the framework's `main`.
    let body_ts = if start_stop {
        start_stop_body_ts
    } else {
        body_ts
    };

    let expanded = quote! {
        // Phase 212.N.9 — rebuild-tracking workaround. Stable Rust
        // proc-macros can't use `proc_macro::tracked_path::path()`;
        // anonymous `const _: &[u8] = include_bytes!(...)` items are
        // tracked by cargo's `include_bytes!` and force a recompile
        // when any tracked file changes.
        #( #tracked_consts )*

        // Issue 0257 — const-assert the model's entity count against the
        // callback capacity that actually compiles in (no-op token stream
        // when the board honors the emitted per-entry sizing).
        #capacity_assert

        // W4b — baked boot-config static; emitted before the framework
        // body so `&NROS_BOOT_CONFIG` is in scope at every overlay use site.
        #boot_config_static_ts

        // RFC-0109 D8 — the session properties baked from the RMW file.
        #session_props_static_ts
        #session_props_track_ts

        // issue 1676 — the baked contract-monitor tables (empty stream for an
        // uncontracted image, which therefore carries none of it).
        #contract_items_ts

        #panic_ts

        #body_ts
    };

    Ok(expanded)
}

/// RFC-0071 D13 — where an entry's registration macros come from, as the
/// tokens that bring them into scope.
///
/// * an OWNED entry whose manifest names its adapter crate
///   (`<entry>_nros_derived`, or the migrating `<entry>_nros_selection`):
///   `use ::<adapter>::{__nros_register_backends, __nros_register_type};`;
/// * a GENERATED entry, whose own source defines both above `nros::main!`:
///   nothing to import;
/// * neither: `None`, and the caller emits [`no_selection_error`].
///
/// Either way the expansion calls `__nros_register_backends!(…)` by bare name,
/// so there is one call shape and two definers. `#[allow(unused_imports)]`
/// because the Zephyr arm uses only the first macro.
fn registration_source(manifest_dir: &Path) -> Option<proc_macro2::TokenStream> {
    if let Some(adapter) = entry_adapter_crate(manifest_dir) {
        return Some(quote! {
            #[allow(unused_imports)]
            use ::#adapter::{__nros_register_backends, __nros_register_type};
        });
    }
    entry_defines_registration(manifest_dir).then(proc_macro2::TokenStream::new)
}

/// `Some(<adapter>)` when the entry's manifest names its generated adapter
/// crate in any dependency table: `<entry>_nros_derived`
/// ([`nros_orchestration_ir::entry_names::adapter_crate_name`]), or the
/// previous spelling `<entry>_nros_selection` while an owned entry migrates.
fn entry_adapter_crate(manifest_dir: &Path) -> Option<Ident> {
    let pkg = entry_env("CARGO_PKG_NAME")?.into_string().ok()?;
    let raw = std::fs::read_to_string(manifest_dir.join("Cargo.toml")).ok()?;
    let doc: toml::Table = toml::from_str(&raw).ok()?;
    let names = [
        nros_orchestration_ir::entry_names::adapter_crate_name(&pkg),
        nros_orchestration_ir::entry_names::legacy_adapter_crate_name(&pkg),
    ];
    let scopes = std::iter::once(&doc).chain(
        doc.get("target")
            .and_then(|t| t.as_table())
            .into_iter()
            .flat_map(|t| t.values().filter_map(|v| v.as_table())),
    );
    let mut keys: Vec<String> = Vec::new();
    for scope in scopes {
        if let Some(deps) = scope.get("dependencies").and_then(|d| d.as_table()) {
            keys.extend(deps.keys().map(|k| k.replace('-', "_")));
        }
    }
    names
        .into_iter()
        .find(|n| keys.contains(n))
        .map(|n| Ident::new(&n, Span::call_site()))
}

/// The message arguments of an emitted `assert!` / `panic!`, as `"{}", "<text>"`.
/// Both macros read a lone message literal as a FORMAT string, so text that
/// carries a brace (a TOML table in a remedy, say) stops the entry compiling
/// with `invalid format string`. Passing the text as the argument of `{}`
/// keeps it verbatim, and const evaluation accepts a `&str` there.
// GitHub #7670.
fn panic_message_args(text: &str) -> proc_macro2::TokenStream {
    let lit = LitStr::new(text, Span::call_site());
    quote! { "{}", #lit }
}

/// How an entry gets an `nros` feature its system declares, for the feature
/// asserts' messages. A generated entry states every feature itself, so the
/// entry that fails one is an entry someone owns, and those get the features
/// from their adapter crate (`nros configure` writes it). When the manifest
/// does not name the adapter, the remedy is the adapter dependency, spelled
/// out; when it does, the adapter is stale. Naming the feature by hand stays
/// possible either way.
fn feature_remedy(feature: &str) -> String {
    let pkg = entry_env("CARGO_PKG_NAME")
        .and_then(|p| p.into_string().ok())
        .unwrap_or_else(|| "<entry>".to_string());
    let adapter = nros_orchestration_ir::entry_names::adapter_crate_name(&pkg);
    let names_adapter = entry_env("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .is_some_and(|d| entry_adapter_crate(&d).is_some());
    if names_adapter {
        format!(
            "This entry depends on its adapter crate `{adapter}`, which carries every \
             feature the system declares, so the adapter is older than the system: run \
             `nros configure` to rewrite it. Or add `{feature}` to this package's `nros` \
             dependency features."
        )
    } else {
        format!(
            "An entry you write gets the features its system declares from its adapter \
             crate, which `nros configure` writes: add `{adapter} = {{ path = \
             \"<workspace>/generated/{dir}/{pkg}\" }}` to this package's \
             `[dependencies]`. Or add `{feature}` to this package's `nros` dependency \
             features.",
            dir = nros_orchestration_ir::entry_names::ADAPTER_DIR,
        )
    }
}

/// RFC-0071 D15 — the `__nros_register_backends!(image)` call an ordinary
/// (OwnedSpin / RTIC) arm makes, registering the backends the IMAGE links
/// because its board crate does not. The board registers every other backend
/// in its own boot path.
///
/// Emitted only when the entry's registration source DEFINES that arm
/// ([`nros_orchestration_ir::entry_names::IMAGE_REGISTRATION_ARM`]): the
/// facade renders it only for an image with such a backend, so every other
/// entry expands exactly as before. An entry with no registration source at
/// all gets nothing here, not [`no_selection_error`]: the board registers
/// (amended ruling 4).
fn image_registration_call(manifest_dir: &Path) -> proc_macro2::TokenStream {
    let arm = nros_orchestration_ir::entry_names::IMAGE_REGISTRATION_ARM;
    let defines_arm =
        |text: &str| text.contains("macro_rules! __nros_register_backends") && text.contains(arm);
    if let Some(adapter) = entry_adapter_crate(manifest_dir) {
        let defined = entry_adapter_dir(manifest_dir, &adapter.to_string())
            .and_then(|d| std::fs::read_to_string(d.join("src/lib.rs")).ok())
            .is_some_and(|s| defines_arm(&s));
        return if defined {
            quote! {
                {
                    #[allow(unused_imports)]
                    use ::#adapter::__nros_register_backends;
                    __nros_register_backends!(image);
                }
            }
        } else {
            proc_macro2::TokenStream::new()
        };
    }
    let defined = ["src/main.rs", "src/lib.rs"]
        .iter()
        .any(|f| std::fs::read_to_string(manifest_dir.join(f)).is_ok_and(|s| defines_arm(&s)));
    if defined {
        quote! { __nros_register_backends!(image); }
    } else {
        proc_macro2::TokenStream::new()
    }
}

/// The directory of the adapter crate `adapter` (hyphens folded) as the
/// entry's manifest path-depends on it, in any dependency table.
/// #6375 -- the image facts the CLI wrote into this entry's adapter crate
/// ([`nros_orchestration_ir::image_facts`]), for `image`. The file is a build
/// input, so it is tracked. An entry with no adapter, or an adapter with no
/// file, states no facts, and the derivation reports them as unknown.
fn image_facts_from_adapter(
    manifest_dir: &Path,
    image: Option<&str>,
    tracked: &mut Vec<PathBuf>,
) -> Result<nros_orchestration_ir::image_facts::ImageFacts, String> {
    let Some(dir) = entry_adapter_crate(manifest_dir)
        .and_then(|a| entry_adapter_dir(manifest_dir, &a.to_string()))
    else {
        return Ok(Default::default());
    };
    let (facts, path) = nros_orchestration_ir::image_facts::read_in(&dir, image)?;
    if let Some(p) = path {
        tracked.push(p);
    }
    Ok(facts)
}

fn entry_adapter_dir(manifest_dir: &Path, adapter: &str) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(manifest_dir.join("Cargo.toml")).ok()?;
    let doc: toml::Table = toml::from_str(&raw).ok()?;
    let scopes = std::iter::once(&doc).chain(
        doc.get("target")
            .and_then(|t| t.as_table())
            .into_iter()
            .flat_map(|t| t.values().filter_map(|v| v.as_table())),
    );
    for scope in scopes {
        let Some(deps) = scope.get("dependencies").and_then(|d| d.as_table()) else {
            continue;
        };
        for (k, v) in deps {
            if k.replace('-', "_") == adapter
                && let Some(p) = v.get("path").and_then(|p| p.as_str())
            {
                return Some(manifest_dir.join(p));
            }
        }
    }
    None
}

/// RFC-0071 D13 — does the entry's own source define the registration
/// macros? A generated entry (`builder::entry::render_source`) writes
/// `__nros_register_backends!` and `__nros_register_type!` at crate root,
/// above its `nros::main!`, so the expansion calls them by bare name.
///
/// Asked of the file rather than assumed, so that a hand-written entry with
/// neither the macros nor a selection package gets [`no_selection_error`]'s
/// message instead of rustc's "cannot find macro".
fn entry_defines_registration(manifest_dir: &Path) -> bool {
    ["src/main.rs", "src/lib.rs"].iter().any(|f| {
        std::fs::read_to_string(manifest_dir.join(f))
            .is_ok_and(|s| s.contains("macro_rules! __nros_register_backends"))
    })
}

/// A registration that has no source to come from is a build error naming
/// the fix, never a silent omission: without it the cffi registry stays empty
/// and `Executor::open` fails at run time with `NoBackend`.
fn no_selection_error(what: &str) -> proc_macro2::TokenStream {
    // RFC-0071 D13.
    let msg = format!(
        "nros::main!: {what} is generated by `nros build` into the image's \
         generated entry, or, for an entry you own, into its \
         adapter crate (`<package>_nros_derived`). This entry has neither. \
         Build it with `nros build`; an owned entry depends on its adapter \
         at `generated/nros-derived/<package>`, which `nros configure` writes."
    );
    quote! { ::core::compile_error!(#msg); }
}

/// Phase 216 final wave — read `[package.metadata.nros.entry]
/// node_pkgs = ["pkg_a", "pkg_b"]` from `Cargo.toml`. Each entry names
/// a Node-pkg crate the Entry pkg depends on; the framework emit
/// (RTIC) splices a `<pkg>::register` call for each into the generated
/// `#[init]` body.
///
/// Returns `Ok(None)` when the key is absent — callers fall back to
/// self-bringup (Entry pkg's own crate name minus the conventional
/// `_entry` suffix, when present).
fn read_entry_node_pkgs(cargo_toml: &Path) -> Result<Option<Vec<String>>, String> {
    let raw = std::fs::read_to_string(cargo_toml).map_err(|e| format!("read: {e}"))?;
    let v: toml::Value = toml::from_str(&raw).map_err(|e| format!("parse toml: {e}"))?;
    let arr = match v
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("nros"))
        .and_then(|n| n.get("entry"))
        .and_then(|e| e.get("node_pkgs"))
    {
        Some(a) => a,
        None => return Ok(None),
    };
    let list = arr
        .as_array()
        .ok_or_else(|| "`node_pkgs` must be an array of strings".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let s = item
            .as_str()
            .ok_or_else(|| "`node_pkgs` entries must be strings".to_string())?;
        out.push(s.to_string());
    }
    Ok(Some(out))
}

/// phase-271 (issue 0110) — read the per-entry executor sizing from
/// `[package.metadata.nros.entry] max_callbacks = N` (+ optional
/// `max_sched_contexts = M`). Returns `Some((max_callbacks, max_sched_contexts))`
/// (`max_sched_contexts` defaulting to `0` = "board uses the build default") or
/// `None` when `max_callbacks` is absent (the executor opens at the build-time
/// default `MAX_CBS`/`ARENA_SIZE`). This is the per-entry, NOT workspace-global,
/// knob (issue #0110 fix-idea 2): a fat native entry declares its own callback
/// table size without a `[env] NROS_EXECUTOR_MAX_CBS` that bloats every lean
/// embedded entry in the same workspace. The hosted (posix) board applies it via
/// [`BoardEntry::run_with_deploy_sized`] → `Executor::open_sized`.
/// phase-366 W7 / RFC-0077 — does this package also produce a `staticlib`?
///
/// If it does, the LIB owns the `#[panic_handler]` and `main!()` must not emit
/// one. rustc demands the lang item wherever it emits an archive, from
/// `lib.rs`'s module tree — a handler emitted here, in the bin target, never
/// reaches the `.a`. One in the lib reaches both, because the bin links the rlib
/// and inherits it.
///
/// Note what this is NOT saying (RFC-0077 amendment 2026-08-18b): not "a
/// staticlib is the image". rustc's notion of a final artifact is not the
/// system's — on Zephyr and the ThreadX CMake path that archive is an INPUT to a
/// link step west or CMake owns. The obligation is real either way, which is the
/// whole reason this is derived here rather than asked of the author.
///
/// So placement is DERIVED from the manifest rather than chosen by the author.
/// The alternative was making those crates say `panic = "own"`, which would
/// overload `own` (it means "I bring my own provider") and ask an example author
/// to know a Rust linkage rule to answer a question about panics.
///
/// Text-scanned, not parsed: this crate reads `Cargo.toml` in three other places
/// the same way, and the shape here is a fixed one-line array.
fn package_emits_staticlib(cargo_toml: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(cargo_toml) else {
        return false;
    };
    let mut in_lib = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_lib = t == "[lib]";
            continue;
        }
        if in_lib && t.starts_with("crate-type") && t.contains("staticlib") {
            return true;
        }
    }
    false
}

fn read_entry_executor_sizing(cargo_toml: &Path) -> Option<(usize, usize)> {
    let raw = std::fs::read_to_string(cargo_toml).ok()?;
    let v: toml::Value = toml::from_str(&raw).ok()?;
    let entry = v
        .get("package")?
        .get("metadata")?
        .get("nros")?
        .get("entry")?;
    let max_cbs = entry.get("max_callbacks")?.as_integer()?;
    if max_cbs <= 0 {
        return None;
    }
    let max_sc = entry
        .get("max_sched_contexts")
        .and_then(|x| x.as_integer())
        .filter(|n| *n > 0)
        .unwrap_or(0);
    Some((max_cbs as usize, max_sc as usize))
}

/// Issue 1766 — the capability axes a self-bringup entry (Form 1 / Form 2)
/// must wire, read from the leaf's own `system.toml`.
///
/// `None` on the model arm (the model states the axes there) and for a leaf
/// with no `system.toml`. Form 1 already read the leaf to find its board.
fn wire_leaf_axes(
    args: &MainArgs,
    manifest_dir: &std::path::Path,
    leaf_decl: Option<&nros_orchestration_ir::leaf_system::LeafSystem>,
    tracked: &mut Vec<PathBuf>,
) -> MacroResult<Option<nros_orchestration_ir::leaf_capabilities::LeafCapabilities>> {
    if args.model.is_some() {
        return Ok(None);
    }
    let read_leaf;
    let leaf = match leaf_decl {
        Some(l) => l,
        None => {
            read_leaf = read_leaf_image(manifest_dir)
                .map_err(|e| syn::Error::new(Span::call_site(), format!("nros::main!: {e}")))?;
            match &read_leaf {
                Some(l) => l,
                None => return Ok(None),
            }
        }
    };
    let file = leaf.origin_path();
    tracked.push(file.to_path_buf());
    nros_orchestration_ir::leaf_capabilities::read_file(&leaf.features, file)
        .map(Some)
        .map_err(|e| syn::Error::new(Span::call_site(), format!("nros::main!: {e}")))
}

/// Issue 1766 — one const-assert per declared axis that the `nros` build
/// carries the axis's feature. `param_services` is asserted by the shared
/// `param_services_call` (phase-314), so it is skipped here rather than
/// reported twice.
fn leaf_axis_assert_tokens(
    caps: &nros_orchestration_ir::leaf_capabilities::LeafCapabilities,
) -> proc_macro2::TokenStream {
    let asserts = caps
        .axes
        .iter()
        // `param_services_call` and `lifecycle_call_tokens` assert their own
        // feature on every arm, so neither is reported twice.
        .filter(|a| a.declared != "param_services" && a.declared != "lifecycle")
        .map(|a| {
            axis_assert_tokens(
                a,
                &format!("this leaf declares `{}` in `[system] features`", a.declared),
            )
        });
    quote! { #( #asserts )* }
}

/// One `const _` assert that this `nros` build carries `axis`'s feature;
/// `declared` says where the system declared the axis.
fn axis_assert_tokens(
    axis: &nros_orchestration_ir::leaf_capabilities::LeafAxis,
    declared: &str,
) -> proc_macro2::TokenStream {
    let flag = Ident::new(axis.compiled_flag, Span::call_site());
    let msg = panic_message_args(&format!(
        // issue 1766.
        "{declared} but this `nros` build does not carry the `{}` feature, so the axis \
         would be silently dropped. {}",
        axis.nros_feature,
        feature_remedy(axis.nros_feature)
    ));
    quote! {
        const _: () = ::core::assert!(::nros::__macro_support::#flag, #msg);
    }
}

/// Issue 1766 follow-up — the capabilities a resolved SystemModel declares,
/// read the way the launch arm wires them.
#[derive(Debug, Default, PartialEq, Eq)]
struct ModelCapabilities {
    /// RFC-0128 D2 — the image has at least one managed node, so its
    /// lifecycle wiring carries the feature assert itself.
    has_managed_nodes: bool,
    /// `param_services` is among the overlay's switches.
    param_services: bool,
    /// phase-461 W6 — `params` is, and `param_services` is not.
    param_store: bool,
    /// Every capability axis the overlay's switches name, de-duplicated.
    axes: Vec<&'static nros_orchestration_ir::leaf_capabilities::LeafAxis>,
}

/// phase-486 W3 -- the switches come from the nano-ros overlay beside the
/// model, never from `execution.features`. RFC-0128 D2 -- lifecycle is per
/// managed node now (`LoadedModel::managed_nodes`), not one image value.
fn model_capabilities(
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Result<ModelCapabilities, String> {
    let has_managed_nodes = !model.managed_nodes().is_empty();
    let features = model.features();
    let mut axes: Vec<&'static nros_orchestration_ir::leaf_capabilities::LeafAxis> = Vec::new();
    for f in &features {
        if let Some(a) = nros_orchestration_ir::leaf_capabilities::axis(f)
            && !axes.iter().any(|x| x.declared == a.declared)
        {
            axes.push(a);
        }
    }
    Ok(ModelCapabilities {
        has_managed_nodes,
        param_services: features.iter().any(|f| f == "param_services"),
        param_store: !features.iter().any(|f| f == "param_services")
            && features.iter().any(|f| f == "params"),
        axes,
    })
}

/// Issue 1766 follow-up — the launch arm's per-axis feature asserts.
///
/// `param_services` is asserted by `param_services_call`, and a WIRED
/// lifecycle by `lifecycle_call_tokens`, so neither is repeated. A model that
/// names `lifecycle` in `execution.features` while no node carries an
/// autostart wires nothing, so that declaration is asserted here.
fn model_axis_assert_tokens(caps: &ModelCapabilities) -> proc_macro2::TokenStream {
    let asserts = caps
        .axes
        .iter()
        .filter(|a| a.declared != "param_services")
        .filter(|a| !(a.declared == "lifecycle" && caps.has_managed_nodes))
        .map(|a| {
            axis_assert_tokens(
                a,
                &format!(
                    "this system declares `{}` in its `system.toml` capability switches",
                    a.declared
                ),
            )
        });
    quote! { #( #asserts )* }
}

/// The const-assert every lifecycle wiring carries: an image that manages a
/// node needs the `lifecycle-services` feature, or the services would be
/// silently dropped.
fn lifecycle_feature_assert() -> proc_macro2::TokenStream {
    let msg = panic_message_args(&format!(
        "this system manages a lifecycle node (a launch `<lifecycle_node>`, or \
         `lifecycle` in a self-bringup's `[system] features`) but this `nros` build \
         does not carry the `lifecycle-services` feature, so the lifecycle services \
         would be silently dropped. {}",
        feature_remedy("lifecycle-services")
    ));
    quote! {
        const _: () = ::core::assert!(
            ::nros::__macro_support::LIFECYCLE_SERVICES_ENABLED,
            #msg
        );
    }
}

/// Lifecycle wiring after the per-node `register` calls, on EVERY arm.
///
/// `managed` says the image registers at least one machine; it carries the
/// `LIFECYCLE_SERVICES_ENABLED` assert (as `param_services_call` carries
/// `PARAM_SERVICES_ENABLED`), because `apply_lifecycle_node` is a no-op
/// without `nros/lifecycle-services`. The launch arm's machines are
/// registered inside each managed node's register call
/// ([`lifecycle_node_call_tokens`]); `self_bringup` is the self-bringup
/// arm's autostart, applied at run time to the nodes whose own code
/// registered a machine (RFC-0128 D2, ruled 2026-11-13). Empty when the
/// image manages no node.
fn lifecycle_call_tokens(managed: bool, self_bringup: Option<u8>) -> proc_macro2::TokenStream {
    if !managed {
        return quote! {};
    }
    let assert = lifecycle_feature_assert();
    let call = self_bringup.map(|code| {
        quote! {
            // issue 0460 — carry the reason. Not a `log::` call: an entry crate
            // need not depend on `log` (`linux_rust_qos_entry` does not).
            runtime.apply_lifecycle_self_bringup(#code).map_err(|reason| {
                ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                    name: "lifecycle",
                    reason,
                }
            })?;
        }
    });
    quote! { #assert #call }
}

/// RFC-0128 D2 (phase-554 W2) — one managed node's machine, registered under
/// the node's own name right after its `register` call, then driven to its
/// own boot autostart (`code`: 0 none / 1 configure / 2 active).
///
/// The node is named exactly as its register call created it (its launch
/// identity), and a failure names it: the capability field reads
/// `lifecycle <fqn>`.
fn lifecycle_node_call_tokens(node: &LoweredNode, code: u8) -> proc_macro2::TokenStream {
    let (name, ns) = node
        .identity_pair()
        .unwrap_or((node.name.as_str(), node.namespace.as_str()));
    let fqn = if ns.trim_matches('/').is_empty() {
        format!("/{name}")
    } else {
        format!("/{}/{name}", ns.trim_matches('/'))
    };
    let what = LitStr::new(&format!("lifecycle {fqn}"), Span::call_site());
    let name = LitStr::new(name, Span::call_site());
    let ns = LitStr::new(ns, Span::call_site());
    quote! {
        runtime.apply_lifecycle_node(#ns, #name, #code).map_err(|reason| {
            ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                name: #what,
                reason,
            }
        })?;
    }
}

/// Issue 0257 — how the emitted entry sizes its executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntrySizing {
    /// No per-entry sizing: the board opens at the build-time `MAX_CBS`.
    BuildDefault,
    /// `[package.metadata.nros.entry] max_callbacks` (+ `max_sched_contexts`).
    Declared(usize, usize),
    /// Derived from the model's entity count (issue 0257).
    Derived(usize),
}

/// Issue 0257 — pick the executor sizing the entry emits.
///
/// Explicit metadata always wins: the author may know about entities the model
/// cannot express (timers, guard conditions) — but it must still be big enough
/// for what the model DOES declare, so an explicit value below the modelled
/// count is a hard bake error rather than a runtime `Full`.
///
/// With no explicit value the model's count derives one
/// ([`nros_orchestration_ir::executor_sizing::derive_max_callbacks`]), and only
/// when that lands above the build default — a lean entry (or any model with no
/// wiring) keeps emitting the pre-0257 unsized call.
fn executor_sizing_for(
    declared: Option<(usize, usize)>,
    model_callbacks: usize,
) -> syn::Result<EntrySizing> {
    use nros_orchestration_ir::executor_sizing as sizing;

    if let Some((cbs, sc)) = declared {
        if model_callbacks > cbs {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "nros::main!: the SystemModel registers {model_callbacks} callback \
                     entities on this entry but `[package.metadata.nros.entry] \
                     max_callbacks = {cbs}` sizes the executor for {cbs}. Raise it to at \
                     least {} in this pkg's Cargo.toml (the count is a lower bound — the \
                     model cannot see timers).",
                    sizing::derive_max_callbacks(model_callbacks)
                ),
            ));
        }
        return Ok(EntrySizing::Declared(cbs, sc));
    }
    let derived = sizing::derive_max_callbacks(model_callbacks);
    if derived > sizing::DEFAULT_MAX_CBS {
        return Ok(EntrySizing::Derived(derived));
    }
    Ok(EntrySizing::BuildDefault)
}

/// Issue 0257 — the loud bake-time capacity check, emitted as a `const` item.
///
/// Only boards that override `BoardEntry::run_with_deploy_sized` honor the
/// sizing the entry emits; every firmware board takes the default trait body
/// and opens at the build-time `NROS_EXECUTOR_MAX_CBS`. For those the model's
/// count is the only advance warning available — and the macro cannot read the
/// compiled `MAX_CBS` (it is materialised by `nros-node`'s build script), so
/// the comparison is emitted as a `const` panic against the real const instead
/// of being decided here.
///
/// Emits nothing when the count is unknown/zero, when the board honors the
/// emitted sizing (which by construction covers the count), or when the board
/// is unknown (`board = <Zst>` form — no deploy key to classify).
fn executor_capacity_assert(
    model_callbacks: usize,
    deploy: Option<&str>,
    sizing: EntrySizing,
) -> proc_macro2::TokenStream {
    use nros_orchestration_ir::executor_sizing as sz;

    let Some(key) = deploy else {
        return quote! {};
    };
    if model_callbacks == 0 || sz::board_honors_entry_sizing(key) {
        return quote! {};
    }
    let advice = match sizing {
        EntrySizing::Declared(cbs, _) => format!(
            "this entry declares `max_callbacks = {cbs}`, but board `{key}` ignores \
             per-entry sizing"
        ),
        _ => format!("board `{key}` ignores per-entry sizing"),
    };
    let msg = format!(
        "nros::main!: the SystemModel registers {model_callbacks} callback entities but the \
         executor callback table compiled in is smaller ({advice}). Raise it in the \
         bringup's `system.toml`: `[image.<id>.knobs.executor] max_cbs = {}`, and \
         rebuild from clean — resizing the executor arena mixes stale objects.",
        sz::derive_max_callbacks(model_callbacks)
    );
    let msg = panic_message_args(&msg);
    quote! {
        const _: () = {
            if #model_callbacks > ::nros::__macro_support::EXECUTOR_MAX_CBS {
                ::core::panic!(#msg);
            }
        };
    }
}

/// Issue 0048 cause 1 — the deploy-overlay values read from the image's
/// deployment identity (`system.toml`). Every field is `Option`
/// (absent key → `None`), baked into a `DeployOverlay` const by
/// [`deploy_overlay_tokens`] and threaded through `BoardEntry::run_with_deploy`.
#[derive(Default)]
struct DeployOverlayLit {
    locator: Option<String>,
    /// RFC-0103 D10f (phase-497 W2) — whether the image states an interface
    /// (or, RFC-0132 D4, a CAN frame device).
    /// The ADDRESS is not resolved here: it needs the board's default network,
    /// its interfaces and a derived MAC, which only the CLI's board catalog
    /// has, so the CLI hands the answer to the build as `NROS_IMAGE_NET` and
    /// the overlay bakes that text verbatim (`DeployOverlay::net`).
    net: bool,
    domain_id: Option<u32>,
    /// The image's link — its locator's scheme, a LINK kind
    /// (`leaf_system::TRANSPORT_KINDS`, RFC-0109 D6), baked as
    /// `nros_platform::LinkKind` (issue 1601).
    transport: Option<String>,
    /// The image's declared RMW (`LeafSystem::rmw`). A board keys backend
    /// registration on THIS, never on `transport` (issue 1601).
    rmw: Option<String>,
    /// Issue 0098 — the ROS graph node name for the primary session, set from the
    /// launch file's single `<node name>` (only when the launch declares exactly
    /// one node). NOT read from `[deploy.*]`: it is a launch identity, threaded
    /// in by the caller after the launch is parsed.
    node_name: Option<String>,
    /// RFC-0109 D8 — whether the image bakes session properties from its
    /// bringup's RMW file; the overlay expression then installs them first.
    session_properties: bool,
}

/// The leaf's deployment identity (RFC-0098 D5), as the overlay the board's
/// compiled-in `Config::default()` is patched with. Absent keys stay `None`,
/// so the firmware keeps its default for them. The values come from
/// `nros_orchestration_ir::leaf_system` — `system.toml`; the retired
/// `[package.metadata.nros.deploy.<board>]` table is refused — never from a manifest walk
/// here.
fn overlay_from_leaf(leaf: &nros_orchestration_ir::leaf_system::LeafSystem) -> DeployOverlayLit {
    let net = &leaf.network;
    DeployOverlayLit {
        locator: net.locator.clone(),
        // RFC-0132 D4 (phase-560 W9.e) -- a CAN frame device rides the same
        // text as a `can` row, so an image that names only a device bakes it
        // too (the predicate the CLI writes the text on,
        // `orchestration::image_net::leaf_states_network`, minus `os_config`,
        // which alone resolves to no row).
        net: !net.net.is_empty() || !net.can.is_empty() || !net.can_tables.is_empty(),
        domain_id: net.domain_id,
        transport: net.transport.clone(),
        rmw: leaf.rmw.clone(),
        // Issue 0098 — not a deployment key; the caller fills this from the
        // parsed launch when it declares exactly one node.
        node_name: None,
        session_properties: false,
    }
}

/// Map a link-kind word (`leaf_system::TRANSPORT_KINDS`) onto its `nros_platform::LinkKind`
/// variant. Total over `leaf_system::TRANSPORT_KINDS` (bound by
/// `link_kind_tests`); anything else — an RMW name in the link slot, which is
/// issue 1601's shape — is an error naming the vocabulary.
fn link_kind_variant(word: &str) -> Result<proc_macro2::Ident, String> {
    let v = match word {
        "serial" => "Serial",
        "tcp" => "Tcp",
        "udp" => "Udp",
        "custom" => "Custom",
        other => {
            return Err(format!(
                // RFC-0086 D2
                "nros::main!: `{other}` is not a link kind — it is one of {}; \
                 the RMW is `rmw = \"…\"`",
                nros_orchestration_ir::leaf_system::TRANSPORT_KINDS.join(", ")
            ));
        }
    };
    Ok(proc_macro2::Ident::new(v, proc_macro2::Span::call_site()))
}

#[cfg(test)]
mod link_kind_tests {
    use super::link_kind_variant;
    use nros_orchestration_ir::leaf_system::TRANSPORT_KINDS;

    /// Every word the leaf reader accepts maps to a `LinkKind` variant, so a
    /// link kind added there without one here fails HERE rather than as an
    /// image whose `transport` bakes a `compile_error!`.
    #[test]
    fn every_transport_kind_maps_to_a_link_kind() {
        for k in TRANSPORT_KINDS {
            assert!(
                link_kind_variant(k).is_ok(),
                "`{k}` has no LinkKind variant"
            );
        }
    }

    /// Issue 1601: an RMW name is not a link kind.
    #[test]
    fn an_rmw_name_is_refused_in_the_link_slot() {
        let e = link_kind_variant("xrce").unwrap_err();
        assert!(e.contains("not a link kind"), "{e}");
    }

    /// Issue 1601, the leaf half, without booting QEMU: the overlay the macro
    /// bakes for the bare-metal XRCE-over-UART image (phase-535 W6: the Rust
    /// workspace's `pubsub_bringup:baremetal_talker_xrce_serial`, which was
    /// the `examples/mps2-an385-baremetal/rust/talker-xrce` leaf) must carry
    /// exactly the pair `nros-board-mps2-an385` registers XRCE on —
    /// `DeployOverlay::selects("xrce", LinkKind::Custom)`, the link its
    /// `custom://uart` locator names (RFC-0109 D6). Before the fix the
    /// board asked for `transport == "xrce"`, which no leaf can state any more,
    /// and the only witness was a QEMU e2e no merge lane runs.
    #[test]
    fn the_xrce_uart_leaf_bakes_the_pair_its_board_registers_on() {
        let bringup = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../examples/workspaces/rust/src/pubsub_bringup");
        let leaf = nros_orchestration_ir::leaf_system::read_image(
            &bringup,
            "baremetal_talker_xrce_serial",
        )
        .expect("pubsub_bringup system.toml must parse")
        .expect("pubsub_bringup must declare baremetal_talker_xrce_serial");
        let lit = super::overlay_from_leaf(&leaf);
        assert_eq!(lit.rmw.as_deref(), Some("xrce"), "the backend is `rmw`");
        assert_eq!(
            lit.transport.as_deref(),
            Some("custom"),
            "the link is the locator's"
        );
        let ts = super::deploy_overlay_tokens(&lit).to_string();
        assert!(
            ts.contains("LinkKind :: Custom")
                && ts.contains("rmw : :: core :: option :: Option :: Some (\"xrce\")"),
            "the baked overlay must carry rmw = xrce over LinkKind::Custom:\n{ts}"
        );
    }
}

/// Bake a [`DeployOverlayLit`] into a `nros_platform::DeployOverlay` struct
/// literal (all fields `Option`, so the board overlays only the present ones).
fn deploy_overlay_tokens(lit: &DeployOverlayLit) -> proc_macro2::TokenStream {
    let locator = match &lit.locator {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    // `env!`, not `option_env!`: an image that states an interface and was
    // built without the CLI (a bare `cargo build` with no generated settings)
    // must not boot the board default address silently. `env!` also records
    // the variable in the crate's dep-info, so a changed address rebuilds.
    let net = if lit.net {
        quote! {
            ::core::option::Option::Some(::core::env!(
                "NROS_IMAGE_NET",
                // RFC-0109 D4.
                "this image names a board network file in `os_config`, which the nano-ros CLI \
                 resolves into NROS_IMAGE_NET — build it with `nros build` (or run \
                 `nros configure` first so cargo reads the generated settings)"
            ))
        }
    } else {
        quote! { ::core::option::Option::None }
    };
    let domain_id = match lit.domain_id {
        Some(d) => quote! { ::core::option::Option::Some(#d) },
        None => quote! { ::core::option::Option::None },
    };
    let transport = match lit.transport.as_deref().map(link_kind_variant) {
        Some(Ok(v)) => quote! {
            ::core::option::Option::Some(::nros::__macro_support::nros_platform::LinkKind::#v)
        },
        // `leaf_system::read` refuses an unknown link kind, so this arm is
        // reached only by a vocabulary that grew on one side; say so at the
        // image's compile rather than baking `None` (issue 1601).
        Some(Err(msg)) => quote! { ::core::compile_error!(#msg) },
        None => quote! { ::core::option::Option::None },
    };
    let rmw = match &lit.rmw {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    let node_name = match &lit.node_name {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    // The overlay is the one expression every board arm evaluates before it
    // opens a session, so the install rides it rather than each arm.
    let install = if lit.session_properties {
        quote! { __nros_install_session_properties(); }
    } else {
        quote! {}
    };
    quote! {
        { #install ::nros::__macro_support::nros_platform::DeployOverlay {
            locator: #locator,
            net: #net,
            domain_id: #domain_id,
            transport: #transport,
            rmw: #rmw,
            node_name: #node_name,
            boot_config: ::core::option::Option::Some(&NROS_BOOT_CONFIG),
        } }
    }
}

/// RFC-0109 D8 (phase-514 W3) — the baked session-property table and the
/// installer the overlay expression calls. Both empty for an image whose
/// bringup ships no lowered RMW file, which therefore carries none of it.
fn session_properties_tokens(
    props: &[(String, String)],
) -> (proc_macro2::TokenStream, proc_macro2::TokenStream) {
    if props.is_empty() {
        return (quote! {}, quote! {});
    }
    let mut rows = Vec::with_capacity(props.len());
    for (k, v) in props {
        let (Ok(k), Ok(v)) = (
            std::ffi::CString::new(k.as_str()),
            std::ffi::CString::new(v.as_str()),
        ) else {
            let msg =
                format!("session property `{k}` (from the bringup's RMW file) holds a NUL byte");
            return (quote! { ::core::compile_error!(#msg); }, quote! {});
        };
        let k = proc_macro2::Literal::c_string(&k);
        let v = proc_macro2::Literal::c_string(&v);
        rows.push(quote! { ::nros::__macro_support::SessionProperty::new(#k, #v) });
    }
    let n = rows.len();
    let statics = quote! {
        static __NROS_SESSION_PROPERTIES: [::nros::__macro_support::SessionProperty; #n] =
            [#(#rows),*];
        fn __nros_install_session_properties() {
            if ::nros::__macro_support::set_session_properties(&__NROS_SESSION_PROPERTIES)
                .is_err()
            {
                ::core::panic!(
                    "the bringup's RMW file lowers to more session properties than the executor holds"
                );
            }
        }
    };
    (statics, quote! { __nros_install_session_properties(); })
}

/// issue 1410 — the namespace that goes into the baked blob's ONE identity slot.
///
/// Same rule as the C/C++ emitter's `boot_config_view`
/// (`nros-cli-core/src/codegen/entry/mod.rs`, issue 0794): identity is a
/// property of a NODE and the blob holds one node's worth of it, so a
/// single-node image bakes that node's namespace and a multi-node image bakes
/// NONE — there is no such thing as "the" namespace of an image running three
/// nodes, and the C side leaves `node_name` and `namespace` together for
/// exactly that reason. The namespace is the one the macro already computed
/// from the node's FQN for the sched task filter's node key (issue 1172), so the
/// blob names the node exactly as the entry creates it.
///
/// An absent namespace yields `None`, which leaves `BOOT_SET_NAMESPACE` CLEAR
/// and lets the resolver fall through to the next RFC-0045 rung. An EMPTY
/// string normalises to `None` here rather than reaching `BakedBootConfig::new`
/// (which would set the bit over `""`, i.e. assert "configured to root" where
/// nothing was configured) — the same normalise-before-the-fold 0794 applies to
/// the session facts.
fn baked_namespace(
    node_instances: &[String],
    node_namespaces: &BTreeMap<String, String>,
) -> Option<String> {
    let [only] = node_instances else {
        return None;
    };
    node_namespaces
        .get(only)
        .filter(|ns| !ns.is_empty())
        .cloned()
}

/// Issue 2372 — the Zephyr arm's executor selector: the image's declared
/// `rmw`, applied to the config the arm opens with. `None` (an image naming no
/// RMW) emits nothing, so such an entry still takes the unique backend.
fn zephyr_rmw_selector_tokens(rmw: Option<&str>) -> proc_macro2::TokenStream {
    match rmw {
        Some(r) => quote! { let config = config.rmw(#r); },
        None => proc_macro2::TokenStream::new(),
    }
}

/// Emit the `NROS_BOOT_CONFIG` static (RFC-0045 W4b).
///
/// A function rather than an inline block so the emitted TOKENS are testable:
/// issue 1410 was a value that existed, was correct, and was never threaded
/// into this call — which a test on the rule alone cannot see.
fn boot_config_static_tokens(
    lit: &DeployOverlayLit,
    namespace: Option<&str>,
    rmw: Option<&str>,
) -> proc_macro2::TokenStream {
    let node_name_opt = match &lit.node_name {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    let locator_opt = match &lit.locator {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    let domain_opt = match lit.domain_id {
        Some(d) => quote! { ::core::option::Option::Some(#d) },
        None => quote! { ::core::option::Option::None },
    };
    let namespace_opt = match namespace {
        Some(s) => quote! { ::core::option::Option::Some(#s) },
        None => quote! { ::core::option::Option::None },
    };
    // `new_with_rmw` only when a selector is baked, so every image that bakes
    // none expands to the same `new(...)` call as before.
    let ctor = match rmw {
        Some(r) => quote! {
            ::nros::BakedBootConfig::new_with_rmw(
                #node_name_opt,
                #locator_opt,
                #domain_opt,
                #namespace_opt,
                ::core::option::Option::Some(#r),
            )
        },
        None => quote! {
            ::nros::BakedBootConfig::new(
                #node_name_opt,
                #locator_opt,
                #domain_opt,
                #namespace_opt,
            )
        },
    };
    quote! {
        #[used]
        #[cfg_attr(target_os = "none", unsafe(link_section = ".nros_boot_config"))]
        #[unsafe(no_mangle)]
        static NROS_BOOT_CONFIG: ::nros::BakedBootConfig = #ctor;
    }
}

/// issue 1410 — the namespace half of the baked boot config, asserted on the
/// TOKENS the macro emits.
///
/// The token stream is the honest level here: the namespace was computed
/// correctly all along (issue 1172's node key reads it), and the defect was
/// that the bake site passed a literal `None` for the fourth argument. Only a
/// test that reads the emitted `BakedBootConfig::new` call can tell those two
/// apart.
#[cfg(test)]
mod baked_boot_config_namespace_tests {
    use super::{BTreeMap, DeployOverlayLit, baked_namespace, boot_config_static_tokens};

    /// The arguments of the emitted `BakedBootConfig::new(...)` call, split at
    /// top-level commas. Position matters — `new` takes `(node_name, locator,
    /// domain_id, namespace)` — so a namespace baked into the wrong slot reads
    /// differently from one baked into the right one.
    fn baked_args(instances: &[&str], namespaces: &[(&str, &str)]) -> Vec<String> {
        let instances: Vec<String> = instances.iter().map(|s| (*s).to_string()).collect();
        let table: BTreeMap<String, String> = namespaces
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        let mut lit = DeployOverlayLit::default();
        // Issue 0098's rule, mirrored so the fixture emits the identity pair the
        // macro really emits: a single-node image names the primary session.
        if let [only] = instances.as_slice() {
            lit.node_name = Some(only.clone());
        }
        let ts =
            boot_config_static_tokens(&lit, baked_namespace(&instances, &table).as_deref(), None)
                .to_string();

        let open = ts
            .find("BakedBootConfig :: new (")
            .map(|i| i + "BakedBootConfig :: new (".len())
            .unwrap_or_else(|| {
                panic!("no `BakedBootConfig::new` call in the emitted static:\n{ts}")
            });
        let mut depth = 0usize;
        let mut args: Vec<String> = Vec::new();
        let mut cur = String::new();
        for ch in ts[open..].chars() {
            match ch {
                '(' => {
                    depth += 1;
                    cur.push(ch);
                }
                ')' if depth == 0 => break,
                ')' => {
                    depth -= 1;
                    cur.push(ch);
                }
                ',' if depth == 0 => {
                    args.push(cur.trim().to_string());
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
        if !cur.trim().is_empty() {
            args.push(cur.trim().to_string());
        }
        assert_eq!(
            args.len(),
            4,
            "`BakedBootConfig::new` takes four arguments; got {args:?}"
        );
        args
    }

    const NONE: &str = ":: core :: option :: Option :: None";

    /// A single-node image bakes that node's namespace, into the namespace
    /// slot, beside the node name it already baked.
    #[test]
    fn a_single_node_image_bakes_its_declared_namespace() {
        let args = baked_args(&["remap_talker"], &[("remap_talker", "/island")]);
        assert_eq!(
            args[3], ":: core :: option :: Option :: Some (\"/island\")",
            "the namespace the macro computed must reach the bake; got {args:?}"
        );
        assert_eq!(
            args[0], ":: core :: option :: Option :: Some (\"remap_talker\")",
            "identity is a pair — the name half must be unchanged; got {args:?}"
        );
    }

    /// The root namespace is a VALUE, not an absence: the C/C++ emitter's
    /// `plan_from_model` derives `/` from an unnamespaced FQN and
    /// `boot_config_view` bakes it with the bit set, so a Rust image built from
    /// the same launch file must produce the same blob. Measured on the C side
    /// (`linux_c_params`, whose `c_params.launch.xml` declares no namespace):
    /// `.set_flags = NROS_BOOT_SET_NODE_NAME | NROS_BOOT_SET_NAMESPACE`,
    /// `.namespace_ = "/"`. (`/` and `""` are the same namespace at runtime —
    /// `names.rs` collapses the root and `node_identity_hash` normalises `""`
    /// to `/` — so this costs nothing but two producers agreeing.)
    #[test]
    fn a_root_node_bakes_the_root_namespace_like_the_c_emitter() {
        let args = baked_args(&["talker"], &[("talker", "/")]);
        assert_eq!(
            args[3], ":: core :: option :: Option :: Some (\"/\")",
            "{args:?}"
        );
    }

    /// The negative direction, which is half the point: nothing declared means
    /// the bit stays CLEAR, so `BootConfig::from_baked` yields `None` and the
    /// resolver falls through to the next RFC-0045 rung instead of reading an
    /// empty string as "configured to root".
    #[test]
    fn an_undeclared_namespace_bakes_none() {
        // Form 2 / no launch: no node instances at all.
        assert_eq!(baked_args(&[], &[])[3], NONE);
        // A node the namespace table has no row for.
        assert_eq!(baked_args(&["talker"], &[])[3], NONE);
        // An EMPTY namespace normalises to `None` before the bake rather than
        // reaching `BakedBootConfig::new` as `Some("")`, which would set the
        // bit over a value nothing asked for.
        assert_eq!(baked_args(&["talker"], &[("talker", "")])[3], NONE);
    }

    /// A multi-node image bakes no namespace: the blob has ONE identity slot
    /// and there is no such thing as "the" namespace of an image running two
    /// nodes. Same arm as the C/C++ emitter's `if plan.nodes.len() != 1`.
    #[test]
    fn a_multi_node_image_bakes_no_namespace() {
        let args = baked_args(
            &["talker", "listener"],
            &[("talker", "/island"), ("listener", "/island")],
        );
        assert_eq!(args[3], NONE, "{args:?}");
    }

    /// Issue 2372 — the Zephyr arm selects the image's declared backend on the
    /// executor config it opens with (that arm never reads `NROS_BOOT_CONFIG`);
    /// an image naming no RMW selects nothing and takes the unique backend.
    #[test]
    fn the_zephyr_arm_selects_the_declared_backend() {
        let with = super::zephyr_rmw_selector_tokens(Some("acme")).to_string();
        assert_eq!(with, "let config = config . rmw (\"acme\") ;", "{with}");
        assert!(super::zephyr_rmw_selector_tokens(None).is_empty());
    }

    /// RFC-0071 D15 (phase-545 W3) — an image whose entry registers its own
    /// backend bakes that backend as its selector, through `new_with_rmw`;
    /// every other image keeps the four-argument `new` (the `None` arm is what
    /// keeps in-tree expansions unchanged).
    #[test]
    fn an_image_registered_backend_is_baked_as_the_selector() {
        let lit = DeployOverlayLit::default();
        let with = boot_config_static_tokens(&lit, None, Some("acme")).to_string();
        assert!(
            with.contains("BakedBootConfig :: new_with_rmw (")
                && with.contains(":: core :: option :: Option :: Some (\"acme\")"),
            "{with}"
        );
        let without = boot_config_static_tokens(&lit, None, None).to_string();
        assert!(
            without.contains("BakedBootConfig :: new (") && !without.contains("new_with_rmw"),
            "{without}"
        );
    }
}

/// phase-267 (non-flat types) — read the `[[register_type]]` entries `nros sync`
/// emits into `nros-bridge.toml` for forwarded messages whose schema can't ride
/// the flat `fields` list. Each is `(rust_path, egress_rmw)`; the macro emits a
/// typed `register::<M>()` per cyclonedds egress so the runtime can stage the
/// Cyclone descriptor from `M::FIELDS` (arbitrary nesting). Best-effort: a parse
/// error yields an empty list.
fn read_register_types(bridge_toml: &Path) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read_to_string(bridge_toml) else {
        return Vec::new();
    };
    let Ok(v) = toml::from_str::<toml::Value>(&raw) else {
        return Vec::new();
    };
    let Some(arr) = v.get("register_type").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|e| {
            let path = e.get("rust_path")?.as_str()?.to_string();
            let rmw = e.get("rmw")?.as_str()?.to_string();
            Some((path, rmw))
        })
        .collect()
}

// =============================================================================
// Phase 228.G — per-sched-task resolution inputs (RFC-0032 §6)
// =============================================================================

/// Issue 1537 - the priority plan of the Zephyr image this expansion is FOR,
/// read from the `.config` `$DOTCONFIG` names.
///
/// `Ok(None)` keeps the sched task key's projection: not a Zephyr expansion, no
/// `$DOTCONFIG` (a host `cargo check` of a Zephyr leaf), or an image that
/// applies no transport priority. The last two print a note saying the table
/// is NOT judged against an image, because "derived from the defaults" and
/// "derived from this image" must not read alike.
///
/// **Reachability, measured** (native_sim/native/64, Zephyr 3.7):
/// zephyr-lang-rust's `rust_cargo_application` runs cargo under
/// `cmake -E env ... DOTCONFIG=<build>/zephyr/.config` AND writes the same
/// `DOTCONFIG` into the leaf's generated `.cargo/config.toml` `[env]`, and
/// cargo hands its environment to rustc - so the variable IS visible to a
/// proc-macro at expansion. This is the one Kconfig value that does reach the
/// Rust lane (issue 0460 is about the knobs cmake exports with `set(ENV)`).
///
/// **Freshness.** A proc-macro has no stable `tracked_path`, so the file goes
/// on `tracked`, which the expansion emits as `include_bytes!` - rustc then
/// lists the `.config` in the crate's dep-info and cargo re-expands after a
/// Kconfig edit. `track_env` makes the expansion name `option_env!("DOTCONFIG")`
/// so a changed or removed VARIABLE rebuilds too.
///
/// The transport-band symbols are read by `nros_entry_lower::zephyr_image`
/// (RFC-0071 D2 keeps them out of this core crate) and classified by
/// `nros_orchestration_ir::priority_plan::zephyr_image_plan` - the same two
/// calls `nros codegen entry --dotconfig` makes, so the roads cannot drift.
fn zephyr_image_plan_from_env(
    rtos: &str,
    span: Span,
    tracked: &mut Vec<PathBuf>,
    track_env: &mut bool,
) -> syn::Result<Option<nros_orchestration_ir::priority_plan::PriorityPlan>> {
    zephyr_image_plan_for(
        rtos,
        std::env::var_os("DOTCONFIG"),
        span,
        tracked,
        track_env,
    )
}

/// [`zephyr_image_plan_from_env`] with the variable's value passed in, so the
/// tests need not mutate the process environment.
fn zephyr_image_plan_for(
    rtos: &str,
    dotconfig: Option<std::ffi::OsString>,
    span: Span,
    tracked: &mut Vec<PathBuf>,
    track_env: &mut bool,
) -> syn::Result<Option<nros_orchestration_ir::priority_plan::PriorityPlan>> {
    use nros_orchestration_ir::priority_plan::{
        ImagePlan, ZEPHYR_TRANSPORT_BAND_DEFAULT, zephyr_image_plan,
    };
    if rtos != "zephyr" {
        return Ok(None);
    }
    *track_env = true;
    let Some(path) = dotconfig.filter(|p| !p.is_empty()) else {
        // issue 1537
        eprintln!(
            "nros::main!: note - no $DOTCONFIG, so the derived Zephyr sched task priorities \
             keep the Kconfig DEFAULTS projection (pool.app [5, 14]) and are NOT judged \
             against any image; a west build sets it"
        );
        return Ok(None);
    };
    let path = PathBuf::from(path);
    // Issue 1537 -- priorities come from the image's own plan.
    let text = std::fs::read_to_string(&path).map_err(|e| {
        syn::Error::new(
            span,
            format!(
                "nros::main!: $DOTCONFIG names {} and it could not be read ({e}); the \
                 derived Zephyr sched task priorities are allocated out of that image's own \
                 plan. Point $DOTCONFIG at that image's `.config` (a `west build` writes it \
                 under `build/zephyr/`)",
                path.display()
            ),
        )
    })?;
    tracked.push(path.clone());
    let origin = path.display().to_string();
    let bands =
        nros_entry_lower::zephyr_image::transport_bands(&text, ZEPHYR_TRANSPORT_BAND_DEFAULT);
    match zephyr_image_plan(&text, &bands, &origin)
        .map_err(|e| syn::Error::new(span, format!("nros::main!: $DOTCONFIG {e}")))?
    {
        ImagePlan::Resolved(plan) => {
            eprintln!(
                "nros::main!: derived sched task priorities allocate out of this image's plan - \
                 {} ({origin})",
                plan.describe_allocation()
            );
            Ok(Some(plan))
        }
        ImagePlan::Unapplied(note) => {
            eprintln!("nros::main!: note - {note}");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod image_plan_tests {
    use super::*;
    use nros_orchestration_ir::priority_plan::{Band, PriorityPlan};

    const GATES: &str = "CONFIG_NUM_COOP_PRIORITIES=16\n\
                         CONFIG_POSIX_PRIORITY_SCHEDULING=y\n\
                         CONFIG_PREEMPT_ENABLED=y\n";

    /// The `.config`, and the scratch that holds it: keep both for the test.
    fn dotconfig(name: &str, body: &str) -> (crate::test_scratch::Scratch, PathBuf) {
        let dir = crate::test_scratch::Scratch::new(&format!("image-plan-{name}"));
        let p = dir.join(".config");
        std::fs::write(&p, body).unwrap();
        (dir, p)
    }

    fn plan_for(
        rtos: &str,
        cfg: Option<&Path>,
    ) -> (syn::Result<Option<PriorityPlan>>, Vec<PathBuf>, bool) {
        let mut tracked = Vec::new();
        let mut env = false;
        let r = zephyr_image_plan_for(
            rtos,
            cfg.map(|p| p.as_os_str().to_owned()),
            Span::call_site(),
            &mut tracked,
            &mut env,
        );
        (r, tracked, env)
    }

    /// Issue 1537 - the two image shapes whose defaults-projection table sits
    /// above / inside the transport. The expansion now allocates out of the
    /// image's own plan, and the `.config` is TRACKED so an edit re-expands.
    #[test]
    fn a_zephyr_expansion_allocates_out_of_the_images_own_plan() {
        let projection = PriorityPlan::for_target("zephyr");
        assert_eq!(projection.app, Band::new(5, 14), "the defaults projection");
        for (name, body, transport, app) in [
            (
                "np32",
                format!("CONFIG_NUM_PREEMPT_PRIORITIES=32\n{GATES}"),
                Band::new(7, 7),
                Band::new(8, 31),
            ),
            (
                "read100",
                format!(
                    "CONFIG_NUM_PREEMPT_PRIORITIES=15\n{GATES}\
                     CONFIG_NROS_ZENOH_READ_PRIORITY=100\n"
                ),
                // RFC-0110 D2 - the read priority is the whole band now; the
                // lease task (default 4) that widened it is gone.
                Band::new(9, 9),
                Band::new(10, 14),
            ),
        ] {
            let (_dir, p) = dotconfig(name, &body);
            let (r, tracked, env) = plan_for("zephyr", Some(&p));
            let plan = r.expect("resolves").expect("a zephyr image plan");
            // The projection's most urgent address is inside/above this
            // image's transport: the defect the re-allocation removes.
            assert!(
                projection.app.lo <= transport.hi,
                "{name} no longer reproduces"
            );
            assert_eq!(plan.reserved["transport"], transport, "{name}");
            assert_eq!(plan.app, app, "{name}");
            assert_eq!(
                tracked,
                vec![p.clone()],
                "{name}: the .config must be tracked"
            );
            assert!(env, "{name}: $DOTCONFIG must be tracked as an env-dep");
        }
    }

    /// The negative direction: a default-band image resolves the projection's
    /// plan exactly, so its derived table is unchanged (the derivation over
    /// equal plans is pinned by `derive::the_default_image_derives_what_the_projection_does`).
    #[test]
    fn a_default_band_image_resolves_exactly_the_projection() {
        let (_dir, p) = dotconfig(
            "default",
            &format!("CONFIG_NUM_PREEMPT_PRIORITIES=15\n{GATES}"),
        );
        let plan = plan_for("zephyr", Some(&p)).0.unwrap().unwrap();
        let projection = PriorityPlan::for_target("zephyr");
        assert_eq!(plan.reserved, projection.reserved);
        assert_eq!(plan.app, projection.app);
        assert_eq!(plan.range, projection.range);
        assert_eq!(plan.direction, projection.direction);
    }

    #[test]
    fn no_dotconfig_or_not_zephyr_keeps_the_projection() {
        let (r, tracked, env) = plan_for("zephyr", None);
        assert!(r.unwrap().is_none());
        assert!(tracked.is_empty());
        assert!(env, "an UNSET $DOTCONFIG must still be an env-dep");
        let (_dir, p) = dotconfig("freertos", "CONFIG_NUM_PREEMPT_PRIORITIES=32\n");
        let (r, tracked, env) = plan_for("freertos", Some(&p));
        assert!(r.unwrap().is_none());
        assert!(tracked.is_empty() && !env);
    }

    #[test]
    fn an_unapplied_image_keeps_the_projection_and_a_bad_file_is_refused() {
        let (_dir, p) = dotconfig("unapplied", "CONFIG_NUM_PREEMPT_PRIORITIES=15\n");
        assert!(plan_for("zephyr", Some(&p)).0.unwrap().is_none());
        let (_dir, p) = dotconfig("bogus", "FOO=1\n");
        let err = plan_for("zephyr", Some(&p)).0.unwrap_err().to_string();
        assert!(err.contains("CONFIG_NUM_PREEMPT_PRIORITIES"), "{err}");
        let missing = p.with_file_name("absent");
        let err = plan_for("zephyr", Some(&missing))
            .0
            .unwrap_err()
            .to_string();
        assert!(err.contains("could not be read"), "{err}");
    }
}

// GitHub #6753.
/// The target's pointer width, as the image's sizing
/// descriptor states it (`[target] pointer_bytes`), for the Rust level frame.
/// `None` when no descriptor is named or it states none: the derivation then
/// takes the widest measured frame, which over-reserves and never under-sizes.
/// A proc macro runs on the host, so this is the one place it learns the
/// target's width.
fn descriptor_pointer_bytes() -> Option<u32> {
    let path = std::path::PathBuf::from(std::env::var_os(nros_sizing_descriptor::DESCRIPTOR_ENV)?);
    let text = std::fs::read_to_string(&path).ok()?;
    let desc = nros_sizing_descriptor::parse(&text, &path).ok()?;
    desc.target
        .pointer_bytes()
        .stated()
        .and_then(|&b| u32::try_from(b).ok())
}

/// Issue 2732 -- refuse a table whose SPAWNED sched tasks take other stacks
/// than the image's sizing descriptor states.
///
/// `nros build` states them (`[image] spawned_sched_task_stack_bytes` and
/// `spawned_sched_tasks_on_app_stack`) from the same resolution and the same
/// `derive_level_stacks_for` this macro runs, through the same
/// `BoardFamily::rust_spawned_task_stacks`. One function on each side, so a
/// mismatch is a difference of INPUT (a stale descriptor, a model the build did
/// not resolve), never of rule. The board's build sized the allocator from the
/// descriptor, so a table that spawns more would run out of it at boot.
///
/// Checks nothing when no descriptor is named, or it states neither fact
/// (the board then counted none and says so), or the family's Rust entry runs
/// no sched tasks.
fn check_spawned_task_stacks(
    table: &ResolvedSchedTaskTable,
    family: Option<nros_entry_lower::BoardFamily>,
) -> Result<(), String> {
    let Some(family) = family else {
        return Ok(());
    };
    let declared: Vec<Option<u64>> = table
        .sched_tasks
        .iter()
        .map(|t| t.stack_bytes.map(u64::from))
        .collect();
    let Some(mine) = family.rust_spawned_task_stacks(&declared) else {
        return Ok(());
    };
    let Some(path) = std::env::var_os(nros_sizing_descriptor::DESCRIPTOR_ENV) else {
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let desc = nros_sizing_descriptor::parse(&text, &path).map_err(|e| e.to_string())?;
    compare_spawned_task_stacks(mine, &desc, &path)
}

fn compare_spawned_task_stacks(
    mine: nros_entry_lower::SpawnedTaskStacks,
    desc: &nros_sizing_descriptor::SizingDescriptor,
    path: &std::path::Path,
) -> Result<(), String> {
    let (Some(&bytes), Some(&on_app)) = (
        desc.image.spawned_sched_task_stack_bytes().stated(),
        desc.image.spawned_sched_tasks_on_app_stack().stated(),
    ) else {
        return Ok(());
    };
    if bytes as u64 == mine.stated_bytes && on_app == mine.on_app_stack {
        return Ok(());
    }
    Err(format!(
        "the image's sched tasks spawn {} bytes of stated stacks and {} task(s) on the app \
         stack, but its sizing descriptor `{}` states {bytes} bytes and {on_app} task(s), and \
         the board sized its allocator from the descriptor. Rebuild with `nros build`, which \
         rewrites the descriptor from this model.",
        mine.stated_bytes,
        mine.on_app_stack,
        path.display()
    ))
}

#[cfg(test)]
mod spawned_task_stack_tests {
    use super::compare_spawned_task_stacks;
    use nros_entry_lower::SpawnedTaskStacks;
    use nros_sizing_descriptor::{Basis, SizingDescriptor, Status};
    use std::path::Path;

    /// Issue 2732 -- a descriptor stating what the table spawns passes, one
    /// stating anything else is refused naming both, and one stating nothing
    /// is not judged.
    #[test]
    fn a_descriptor_that_disagrees_with_the_table_is_refused() {
        let mine = SpawnedTaskStacks {
            stated_bytes: 0,
            on_app_stack: 1,
        };
        let mut d = SizingDescriptor::new("e", Status::Derived, Basis::Contract);
        assert!(compare_spawned_task_stacks(mine, &d, Path::new("d.toml")).is_ok());
        d.image
            .set_spawned_sched_task_stack_bytes(Some(0))
            .set_spawned_sched_tasks_on_app_stack(Some(1));
        assert!(compare_spawned_task_stacks(mine, &d, Path::new("d.toml")).is_ok());
        d.image.set_spawned_sched_task_stack_bytes(Some(10_240));
        let e = compare_spawned_task_stacks(mine, &d, Path::new("d.toml")).unwrap_err();
        assert!(
            e.contains("spawn 0 bytes") && e.contains("states 10240 bytes"),
            "{e}"
        );
        assert!(e.contains("`nros build`"), "{e}");
    }
}

// GitHub #6326 -- RFC-0151 D6: the driver makes the checks; this road prints.
/// The real-time driver's contract-level checks this expansion makes on
/// `model` (read from `origin`), where `derives` says whether it runs the
/// driver on the image afterwards: every finding printed, and the error when
/// one refuses.
fn contract_stop(
    model: &ros_launch_manifest_model::SystemModel,
    derives: bool,
    origin: &str,
) -> Result<(), String> {
    use nros_orchestration_ir::callback_record::FixedPointFollows;
    let report = nros_rt_driver::check_contract(
        model,
        FixedPointFollows::when(derives),
        &format!("model `{origin}`"),
    )
    .report("nros::main!");
    for line in &report.lines {
        eprintln!("{line}");
    }
    report.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod contract_stop_tests {
    use super::*;
    use nros_orchestration_ir::callback_record::DERIVED_LATER;

    /// An image where `/r` samples `/x` (`sampled: true`, no key of its own),
    /// which `/a/fast`, a 100 Hz timer, publishes: its release is derived
    /// later. No execution time is stated, so the fixed point cannot bound
    /// it. With `safety`, `/r/read` supervises a deadline.
    fn model(safety: bool) -> ros_launch_manifest_model::SystemModel {
        let timer = |hz: u32| {
            format!(
                "      trigger:\n        kind: timer\n        value:\n          rate_hz: {hz}\n"
            )
        };
        let supervise = if safety {
            "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /r/read\n\
             \x20       mechanism: timer\n"
        } else {
            ""
        };
        let yaml = format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n\
             \x20   /a:\n      scope: /\n      pkg: a_pkg\n      exec: a\n\
             \x20   /r:\n      scope: /\n      pkg: r_pkg\n      exec: r\n\
             \x20 topics:\n    /x:\n      type: std_msgs/msg/Empty\n      pub: [/a/out]\n\
             \x20     sub: [/r/x]\n\
             execution: {{}}\ncontracts:\n  node_paths:\n\
             \x20   /a/fast:\n      output: [/a/out]\n{}\
             \x20   /r/read:\n      output: []\n{}{supervise}\
             \x20 sub_endpoints:\n    /r/x:\n      state: true\n",
            timer(100),
            timer(10)
        );
        ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml).expect("the model parses")
    }

    /// The driver run as this expansion runs it, each node in group `main`,
    /// under the `[lints]` table `lints`.
    fn compiled(
        model: &ros_launch_manifest_model::SystemModel,
        lints: &[(&str, &str)],
    ) -> nros_rt_driver::Compilation {
        let groups = nros_orchestration_ir::entry_groups::model_node_groups(
            model,
            |_| true,
            |_, _| vec!["main".to_string()],
        );
        assert!(nros_orchestration_ir::entry_groups::declined(model, "zephyr", &groups).is_none());
        let raw: BTreeMap<String, String> = lints
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        nros_rt_driver::compile(
            &nros_rt_driver::Inputs {
                model,
                callback_groups: &groups,
                facts: &Default::default(),
            },
            &nros_rt_driver::Target {
                rtos: "zephyr",
                priority_plan: None,
            },
            &nros_rt_driver::Options {
                lints: nros_rt_driver::lint_table(&raw, "system.toml").expect("a valid table"),
                ..Default::default()
            },
        )
    }

    // GitHub #6812.
    /// The macro's S1 stop for a release derived later. When the expansion
    /// declines to derive (no callback group), nothing derives it, so the
    /// stop is made. When it derives, the stop leaves it to the driver,
    /// whose fixed point cannot bound it here and which re-makes the S1
    /// refusal, the one the expansion stops on before any lint: lowering
    /// `rt-unbounded-release` in `[lints]` does not expand the image.
    #[test]
    fn a_safety_image_whose_derived_release_is_unbounded_stops_the_macro() {
        let model = model(true);
        let groupless = BTreeMap::new();
        assert!(
            nros_orchestration_ir::entry_groups::declined(&model, "zephyr", &groupless).is_some()
        );
        let msg = contract_stop(&model, false, "m.yaml").expect_err("nothing derives it");
        assert!(msg.contains("error[NROS-0047]: /r/x: "), "{msg}");
        assert!(!msg.contains(DERIVED_LATER), "{msg}");

        contract_stop(&model, true, "m.yaml").expect("left to the driver");
        for lints in [
            &[][..],
            &[("rt-unbounded-release", "warn")][..],
            &[("rt-unbounded-release", "allow")][..],
        ] {
            let error = compiled(&model, lints)
                .report("nros::main!")
                .error
                .unwrap_or_else(|| panic!("{lints:?}: the safety image stops"));
            assert!(
                error.contains("error[NROS-0047]: /r/x")
                    && error.contains("no release bound on /r/x")
                    && error.contains("nodes.r.sub.x.arrival_curve.min_interarrival"),
                "{lints:?}: {error}"
            );
            assert!(!error.contains(DERIVED_LATER), "{lints:?}: {error}");
        }
    }

    // GitHub #6812.
    /// On an image that supervises nothing, the same release is the
    /// `rt-unbounded-release` lint alone: at `warn` the macro expands and
    /// prints the warning.
    #[test]
    fn a_plain_image_whose_derived_release_is_unbounded_expands_the_macro_with_a_warning() {
        let model = model(false);
        contract_stop(&model, true, "m.yaml").expect("nothing supervised");
        let c = compiled(&model, &[("rt-unbounded-release", "warn")]);
        assert!(c.schedule.refusals.is_empty(), "{:?}", c.schedule.refusals);
        let report = c.report("nros::main!");
        assert_eq!(report.error, None);
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("warning") && l.contains("rt-unbounded-release")),
            "{:?}",
            report.lines
        );
    }
}

/// The RTOS key `resolve_sched_tasks` expects, which picks the
/// `[tasks.<name>.<rtos>]` sub-table, for the board this entry resolved.
///
/// Issue 1285 follow-up. This was a SUBSTRING match on the deploy key with a
/// `posix` fallback. It now has two arms, and neither reads the spelling of the
/// key:
///
/// - `Some(key)`: the entry named its board by key. The key has already passed
///   `board_path_for`, since an unknown key is a compile error above, so it is
///   a row of the Rust pack's table. Its RTOS comes from
///   `nros_entry_lower::BOARD_KEYS` through `sched_task_rtos_key_for`. That is the
///   lookup the CLI's `plan_from_model` uses for the same Rust keys, so the two
///   Rust producers now agree.
///
///   A Rust key with NO RTOS family (`mps2-an385-baremetal`, `mps2-an385`) gets `NO_RTOS_SCHED_TASK_KEY`, which selects no sub-table. The
///   substring match gave those keys the host's sub-table. An authored sched task on
///   such a board is now refused by `resolve_sched_tasks`, and no in-tree leaf
///   authors one.
/// - `None`: an explicit `board = X`. There is no key to look up, and the ZST
///   may be an out-of-tree board this macro has never seen. It keeps the
///   documented host default, the native dev target's `posix` sub-table. That
///   is a stated default, not a derivation. Changing it would move every
///   explicit-`LinuxBoard` entry that authors host sched tasks.
fn derive_target_rtos(
    deploy: Option<&str>,
    family: Option<nros_entry_lower::BoardFamily>,
) -> String {
    match deploy {
        Some(_) => family.map_or(
            nros_entry_lower::NO_RTOS_SCHED_TASK_KEY,
            nros_entry_lower::BoardFamily::sched_task_rtos_key,
        ),
        None => nros_entry_lower::BoardFamily::Linux.sched_task_rtos_key(),
    }
    .to_string()
}

/// The board's RTOS family: its descriptor's `platform` when a descriptor
/// reached this expansion, else the in-tree key table.
///
/// Issue 3049. The family decides the entry shape, the sched-task sub-table,
/// the spawned-stack check and the task memory, and it came from the in-tree
/// key list alone, so an out-of-tree board had none: a Zephyr one got the
/// owned-spin entry and did not compile. The descriptor is the board's own
/// statement; an in-tree board's descriptor agrees with its key
/// (`nros_entry_lower`'s `every_in_tree_descriptor_platform_agrees_with_its_key_family`).
fn board_family_of(
    deploy: Option<&str>,
    descriptor: Option<&nros_orchestration_ir::DescriptorBoot>,
) -> Option<nros_entry_lower::BoardFamily> {
    descriptor
        .and_then(|d| d.platform.as_deref())
        .and_then(nros_entry_lower::family_for_platform)
        .or_else(|| deploy.and_then(|k| nros_entry_lower::board_family(k).ok()))
}

#[cfg(test)]
mod target_rtos_tests {
    use super::{board_family_of, derive_target_rtos};

    /// Every key the macro can reach with `Some` is a Rust-pack key, and each
    /// one answers from the family table.
    #[test]
    fn every_rust_pack_key_answers_from_the_family_table() {
        for key in nros_orchestration_ir::board_path_keys() {
            let want = nros_entry_lower::board_family(key).map_or(
                nros_entry_lower::NO_RTOS_SCHED_TASK_KEY,
                nros_entry_lower::BoardFamily::sched_task_rtos_key,
            );
            assert_eq!(
                derive_target_rtos(Some(key), board_family_of(Some(key), None)),
                want,
                "`{key}`"
            );
        }
    }

    /// The no-RTOS keys the substring match answered `posix` for. None of
    /// them is a host, and none has an RTOS.
    #[test]
    fn no_rtos_rust_keys_select_no_sub_table() {
        for key in ["mps2-an385-baremetal", "mps2-an385"] {
            assert_eq!(
                derive_target_rtos(Some(key), board_family_of(Some(key), None)),
                nros_entry_lower::NO_RTOS_SCHED_TASK_KEY,
                "`{key}`"
            );
        }
    }

    /// Every RTOS key the Rust pack knows keeps the RTOS it had.
    #[test]
    fn rtos_keys_keep_their_rtos() {
        for (key, rtos) in [
            ("linux", "posix"),
            ("freertos", "freertos"),
            ("mps2-an385-freertos", "freertos"),
            ("zephyr", "zephyr"),
            ("nuttx", "nuttx"),
            ("nuttx-riscv", "nuttx"),
            ("rv-virt-nuttx", "nuttx"),
            ("qemu-armv7a-nuttx", "nuttx"),
            ("threadx-linux", "threadx"),
            ("threadx-riscv64", "threadx"),
            ("rv-virt-threadx", "threadx"),
        ] {
            assert_eq!(
                derive_target_rtos(Some(key), board_family_of(Some(key), None)),
                rtos,
                "`{key}`"
            );
        }
    }

    /// A name that CONTAINS an RTOS name is not that RTOS. The macro cannot
    /// reach these with `Some` today, because `board_path_for` refuses them
    /// first. So this pins the lookup rather than the entry: if that gate is
    /// ever loosened, `my-freertos-board` must not be read as FreeRTOS from its
    /// spelling.
    #[test]
    fn a_key_containing_an_rtos_name_is_not_that_rtos() {
        for key in [
            "my-freertos-board",
            "zephyr-custom",
            "nuttx-fork",
            "threadx-port",
        ] {
            assert_eq!(
                derive_target_rtos(Some(key), board_family_of(Some(key), None)),
                nros_entry_lower::NO_RTOS_SCHED_TASK_KEY,
                "`{key}`"
            );
        }
    }

    #[test]
    fn an_explicit_board_keeps_the_documented_host_default() {
        assert_eq!(derive_target_rtos(None, None), "posix");
    }
}

/// issue 1571 — the spawned sched tasks' executor backing, as ONE named static the
/// ENTRY owns: `sched_tasks - 1` slots (the boot sched task takes the `EXECUTOR_BACKING`
/// road through `Executor::open`), each exactly one default executor's worth.
///
/// The C/C++ method (issue 1568's `__nros_sched_task_executor_storage`), not a second
/// one: the sched task count is known HERE, at expansion time, so the reservation is
/// sized and placed by the entry and the board only hands out slots. Before
/// this every spawned Rust sched task `Box::leak`ed its backing — the right size, but
/// on the heap, where `mem-report` cannot see it and the link does not price it.
///
/// Emitted as a block EXPRESSION so both multi-sched-task arms (OwnedSpin and Zephyr)
/// splice it straight into their `run_sched_tasks(…)` argument list.
fn sched_task_executor_backing_tokens(table: &ResolvedSchedTaskTable) -> proc_macro2::TokenStream {
    let spawned = table.sched_tasks.len().saturating_sub(1);
    quote! {
        {
            static __NROS_SCHED_TASK_EXECUTOR_BACKING: ::nros::SchedTaskExecutorBacking<#spawned> =
                ::nros::SchedTaskExecutorBacking::new();
            __NROS_SCHED_TASK_EXECUTOR_BACKING.take()
        }
    }
}

/// issue 1598 — each spawned sched task's TASK memory (stack + control block) as
/// statics the ENTRY owns, for a board family whose sched task runner takes it
/// (`nros_entry_lower::CAbiRunners::sched_task_memory`) and has a Rust twin
/// (`run_sched_tasks_with_task_memory`) — FreeRTOS. `None` for every other board,
/// and for an explicit `board = X` (no deploy key, so no family to ask).
///
/// The sizes come from the SAME lowering the C/C++ packs read
/// (`SchedTaskMemory::stacks`): a sched task's declared `stack_bytes`, or the
/// family's stated default, with the boot sched task — which runs on the boot task —
/// left out. The rows are in spawn order, which for a last-boots family is
/// sched task order minus the last; the board refuses a table that boots elsewhere.
fn sched_task_memory_tokens(
    table: &ResolvedSchedTaskTable,
    family: Option<nros_entry_lower::BoardFamily>,
) -> Option<proc_macro2::TokenStream> {
    use nros_entry_lower::BoardFamily;
    let family = family?;
    // The control block: FreeRTOS takes it from the entry (`StaticTask_t`, the
    // stated bound); Zephyr keeps `struct k_thread` in its pool (issue 1232 —
    // a Rust entry cannot size it), so its region is empty.
    let tcb_u64s = match family {
        BoardFamily::Freertos => quote! { ::nros::SCHED_TASK_TCB_U64S },
        BoardFamily::Zephyr => quote! { 0 },
        _ => return None,
    };
    let declared: Vec<Option<u64>> = table
        .sched_tasks
        .iter()
        .map(|t| t.stack_bytes.map(|b| b as u64))
        .collect();
    // Spawn order: every sched task but the boot one. A 0-byte row is "the port's
    // default" (Zephyr's pool slot, sized by a Kconfig knob the cargo lane
    // cannot read — issue 0460), so it gets NO static and a NONE row. The same
    // call states these to the stack-floor check (issue 2784).
    let stacks: Vec<u64> = family
        .rust_entry_task_stacks(&declared)?
        .into_iter()
        .flatten()
        .collect();
    let n = stacks.len();
    let mut statics = Vec::new();
    let mut rows = Vec::new();
    for (i, bytes) in stacks.iter().enumerate() {
        if *bytes == 0 {
            rows.push(quote! { ::nros::SchedTaskMemoryRaw::NONE });
            continue;
        }
        let ident = quote::format_ident!("__NROS_SCHED_TASK_MEMORY_{}", i);
        let words = (*bytes as usize).div_ceil(8);
        statics.push(quote! {
            static #ident: ::nros::SchedTaskMemory<#words, { #tcb_u64s }> =
                ::nros::SchedTaskMemory::new();
        });
        rows.push(quote! { #ident.raw() });
    }
    Some(quote! {
        {
            #( #statics )*
            static __NROS_SCHED_TASK_MEMORY: ::nros::SchedTaskMemorySet<#n> =
                ::nros::SchedTaskMemorySet::new([ #( #rows ),* ]);
            __NROS_SCHED_TASK_MEMORY.take()
        }
    })
}

/// Emit a `&[SchedTaskSpec]` literal from the resolved sched task table (Phase 228.G,
/// RFC-0032 §5). `priority` is the raw per-RTOS value; `groups` is the sched task's
/// distinct callback-group ids (the executor's `active_groups` filter).
/// phase-462 W4c -- what each executor's mode tables carry beyond the rows.
struct ModeTokens<'a> {
    sched_task: &'a nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines,
    switch: &'a [(u32, String)],
    /// The one sched task of a single-sched-task entry, whose executor is the one table.
    single_sched_task: Option<&'a str>,
}

/// GitHub #7325 -- the E2E companion table's items and install call for the
/// topics this entry's nodes receive as companion frames: nothing for none.
fn companion_tokens(
    rows: &[nros_orchestration_ir::e2e_companion::CompanionRow],
) -> syn::Result<(proc_macro2::TokenStream, proc_macro2::TokenStream)> {
    let rendered = nros_orchestration_ir::e2e_companion::render_companion_rs(
        rows,
        nros_orchestration_ir::contract_monitors::RenderPaths::NROS,
    );
    if rendered.is_empty() {
        return Ok((quote! {}, quote! {}));
    }
    let body: proc_macro2::TokenStream = rendered.parse().map_err(|e| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("nros::main!: internal error rendering the E2E companion table: {e}"),
        )
    })?;
    Ok((
        quote! {
            #[doc(hidden)]
            #[allow(dead_code)]
            mod __nros_e2e_companion { #body }
        },
        quote! { __nros_e2e_companion::nros_install_companions(); },
    ))
}

// GitHub #7573.
/// The deadline-released reactions table a Rust entry bakes, and the call that
/// installs it before any subscription is created.
fn qos_deadline_tokens(
    rows: &[nros_orchestration_ir::qos_deadline::QosDeadlineRuntimeRow],
) -> syn::Result<(proc_macro2::TokenStream, proc_macro2::TokenStream)> {
    let rendered = nros_orchestration_ir::qos_deadline::render_qos_deadline_rs(
        rows,
        nros_orchestration_ir::contract_monitors::RenderPaths::NROS,
    );
    if rendered.is_empty() {
        return Ok((quote! {}, quote! {}));
    }
    let body: proc_macro2::TokenStream = rendered.parse().map_err(|e| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("nros::main!: internal error rendering the deadline reactions table: {e}"),
        )
    })?;
    Ok((
        quote! {
            #[doc(hidden)]
            #[allow(dead_code)]
            mod __nros_qos_deadline { #body }
        },
        quote! { __nros_qos_deadline::nros_install_qos_deadlines(); },
    ))
}

/// A sched task's `(node, namespace, group)` members, sorted, and the FQNs of
/// their nodes: what slices a per-executor contract table to the executor
/// whose nodes it watches, and what its install selects that executor by
/// (`Executor::group_active` on the first member).
fn sched_task_members(
    t: &nros_orchestration_ir::ResolvedSchedTask,
    node_namespaces: &BTreeMap<String, String>,
) -> (Vec<(String, String, String)>, BTreeSet<String>) {
    let mut members: Vec<(String, String, String)> = t
        .members
        .iter()
        .map(|(node, g)| {
            let ns = node_namespaces
                .get(node.as_str())
                .cloned()
                .unwrap_or_else(|| "/".to_string());
            (node.clone(), ns, g.clone())
        })
        .collect();
    members.sort();
    members.dedup();
    let fqns = members
        .iter()
        .map(|(n, ns, _)| match ns.as_str() {
            "/" => format!("/{n}"),
            ns => format!("{}/{n}", ns.trim_end_matches('/')),
        })
        .collect();
    (members, fqns)
}

// GitHub #7749.
/// The miss-window table a Rust entry bakes, and the call that installs it,
/// before any node exists, on the executor whose nodes register its
/// callbacks: one table for a single executor; on a sched-task entry one per
/// sched task holding the rows of THAT task's nodes, selected at run time as
/// [`contract_monitor_tokens`] selects its tables. Both streams are empty
/// when there are no rows.
fn miss_window_tokens(
    rows: &[nros_orchestration_ir::miss_window::MissWindowRow],
    multi_sched_task: Option<&ResolvedSchedTaskTable>,
    node_namespaces: &BTreeMap<String, String>,
) -> syn::Result<(proc_macro2::TokenStream, proc_macro2::TokenStream)> {
    use nros_orchestration_ir::{
        contract_monitors::RenderPaths, miss_window::render_miss_window_rs,
    };
    if rows.is_empty() {
        return Ok((quote! {}, quote! {}));
    }
    type Member = Option<(String, String, String)>;
    let tables: Vec<(Member, Vec<_>)> = match multi_sched_task {
        None => vec![(None, rows.to_vec())],
        Some(table) => table
            .sched_tasks
            .iter()
            .filter_map(|t| {
                let (members, fqns) = sched_task_members(t, node_namespaces);
                let t_rows: Vec<_> = rows
                    .iter()
                    .filter(|r| fqns.contains(&r.node_fqn))
                    .cloned()
                    .collect();
                (!t_rows.is_empty()).then(|| (members.into_iter().next(), t_rows))
            })
            .collect(),
    };
    let mut items = Vec::new();
    let mut installs = Vec::new();
    for (k, (member, t_rows)) in tables.iter().enumerate() {
        let module = Ident::new(&format!("__nros_miss_windows_{k}"), Span::call_site());
        let body: proc_macro2::TokenStream = render_miss_window_rs(t_rows, RenderPaths::NROS)
            .parse()
            .map_err(|e| {
                syn::Error::new(
                    Span::call_site(),
                    format!("nros::main!: internal error rendering the miss windows: {e}"),
                )
            })?;
        items.push(quote! {
            #[doc(hidden)]
            #[allow(dead_code, non_upper_case_globals)]
            mod #module { #body }
        });
        installs.push((
            member.clone(),
            quote! {
                unsafe {
                    ::nros::contract::install_contract_miss_windows(
                        __nros_exec,
                        &#module::NROS_MISS_WINDOWS,
                    )
                }
            },
        ));
    }
    let dispatch = match multi_sched_task {
        None => installs[0].1.clone(),
        Some(_) => {
            let arms = installs.iter().map(|(member, install)| {
                let (n, ns, g) = member.clone().unwrap_or_default();
                quote! {
                    if unsafe { &*(__nros_exec as *const ::nros::Executor<'static>) }
                        .group_active(#n, #ns, #g)
                    {
                        #install
                    } else
                }
            });
            quote! { #( #arms )* { ::core::result::Result::Ok(()) } }
        }
    };
    Ok((
        quote! { #( #items )* },
        quote! {
            {
                let __nros_exec = runtime.runtime.executor_handle();
                let __nros_installed: ::core::result::Result<(), &'static str> = #dispatch;
                __nros_installed.map_err(|reason| {
                    ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                        name: "contract_miss_windows",
                        reason,
                    }
                })?;
            }
        },
    ))
}

/// Issue 1676 — the contract-monitor tables a Rust entry bakes, and the call
/// that installs them on the executor a register body runs against.
///
/// One table per executor, sliced the way the C/C++ packs slice theirs
/// (`lower.rs::monitor_table`): the single executor gets every row of the
/// nodes the entry deploys; a sched-task entry gets one table per sched task holding the
/// rows of THAT sched task's nodes, so a rate rule is checked on the executor whose
/// publisher bumps the cell and nowhere else. The rendering is
/// `contract_monitors::render_monitor_rs_at` — the text the CLI bakes into
/// `system_monitors.rs`, rooted at `::nros` — wrapped in a module per table.
///
/// The sched-task closure is ONE closure the board runs once per sched task executor,
/// so the call picks its table at run time: a sched task executor admits exactly its
/// own `(node, namespace, group)` members (`Executor::group_active`), and the
/// first member of each sched task's table names it.
///
/// Both streams are empty when there are no rows, so an uncontracted image is
/// byte-identical to before.
fn contract_monitor_tokens(
    rows: &(
        Vec<nros_orchestration_ir::contract_monitors::MonitorRow>,
        Vec<nros_orchestration_ir::contract_monitors::AgeRow>,
    ),
    // phase-462 W4 -- `(mode, rows, ages)` per contract mode, in mode-id order,
    // sliced to the deployed nodes like `rows`.
    modes: &[(
        String,
        Vec<nros_orchestration_ir::contract_monitors::MonitorRow>,
        Vec<nros_orchestration_ir::contract_monitors::AgeRow>,
    )],
    multi_sched_task: Option<&ResolvedSchedTaskTable>,
    node_namespaces: &BTreeMap<String, String>,
    // phase-462 W3b -- the model whose hazards the tables may observe; `None`
    // on a road that resolved no model (no hazards, as before).
    model: Option<&ros_launch_manifest_model::SystemModel>,
    modes_extra: &ModeTokens<'_>,
) -> (proc_macro2::TokenStream, proc_macro2::TokenStream) {
    use nros_orchestration_ir::contract_monitors::{
        RenderPaths, hazard_rows, render_monitor_rs_full, row_node_fqn,
    };
    let (mons, ages) = rows;
    if mons.is_empty() && ages.is_empty() {
        return (quote! {}, quote! {});
    }
    // (selector member, rows, ages, per-mode (rows, ages)) per executor table.
    type Member = Option<(String, String, String)>;
    type ModeSlice = Vec<(
        Vec<nros_orchestration_ir::contract_monitors::MonitorRow>,
        Vec<nros_orchestration_ir::contract_monitors::AgeRow>,
    )>;
    // phase-462 W4c -- each table's sched task name, for its deadline rows: a sched task
    // executor's sched task runs under that executor's DEFAULT sched context (id 0).
    let mut sched_task_of: Vec<Option<String>> = Vec::new();
    let mut tables: Vec<(Member, Vec<_>, Vec<_>, ModeSlice)> = Vec::new();
    match multi_sched_task {
        None => {
            sched_task_of.push(modes_extra.single_sched_task.map(str::to_string));
            tables.push((
                None,
                mons.clone(),
                ages.clone(),
                modes
                    .iter()
                    .map(|(_, r, a)| (r.clone(), a.clone()))
                    .collect(),
            ));
        }
        Some(table) => {
            for t in &table.sched_tasks {
                let (members, fqns) = sched_task_members(t, node_namespaces);
                let t_mons: Vec<_> = mons
                    .iter()
                    .filter(|r| fqns.contains(row_node_fqn(&r.fqn)))
                    .cloned()
                    .collect();
                let t_ages: Vec<_> = ages
                    .iter()
                    .filter(|r| fqns.contains(row_node_fqn(&r.fqn)))
                    .cloned()
                    .collect();
                if t_mons.is_empty() && t_ages.is_empty() {
                    continue;
                }
                // phase-462 W4 -- each mode's rows, sliced by the same FQNs, so
                // a variant is row for row the sched task's base table.
                let t_modes: ModeSlice = modes
                    .iter()
                    .map(|(_, r, a)| {
                        (
                            r.iter()
                                .filter(|r| fqns.contains(row_node_fqn(&r.fqn)))
                                .cloned()
                                .collect(),
                            a.iter()
                                .filter(|r| fqns.contains(row_node_fqn(&r.fqn)))
                                .cloned()
                                .collect(),
                        )
                    })
                    .collect();
                // A sched task with no members admits every group (the wildcard), so
                // it cannot be told apart by asking; it has no nodes, so no
                // rows either, and was skipped above.
                sched_task_of.push(Some(t.name.clone()));
                tables.push((members.into_iter().next(), t_mons, t_ages, t_modes));
            }
        }
    }
    let mut items = Vec::new();
    let mut installs = Vec::new();
    for (k, (member, t_mons, t_ages, t_modes)) in tables.iter().enumerate() {
        let module = Ident::new(&format!("__nros_contract_monitors_{k}"), Span::call_site());
        let hazards = model
            .map(|m| hazard_rows(m, t_mons, t_ages))
            .unwrap_or_default();
        let mut rendered = render_monitor_rs_full(t_mons, t_ages, &hazards, RenderPaths::NROS);
        let slices: Vec<(&[_], &[_])> = t_modes
            .iter()
            .map(|(r, a)| (r.as_slice(), a.as_slice()))
            .collect();
        let sched_task = sched_task_of[k].as_deref();
        let extras = nros_orchestration_ir::mode_variants::ModeExtras {
            deadlines: nros_orchestration_ir::mode_variants::deadline_rows(
                modes_extra.sched_task,
                |t| (Some(t) == sched_task).then_some(0),
            ),
            switch: modes_extra.switch.to_vec(),
        };
        rendered.push_str(
            &nros_orchestration_ir::mode_variants::render_mode_tables_rs(
                &slices,
                &extras,
                RenderPaths::NROS,
            ),
        );
        let body: proc_macro2::TokenStream = match rendered.parse() {
            Ok(ts) => ts,
            Err(e) => {
                let msg = format!("nros::main!: internal error rendering the monitor table: {e}");
                return (quote! { ::core::compile_error!(#msg); }, quote! {});
            }
        };
        items.push(quote! {
            #[doc(hidden)]
            #[allow(dead_code, non_upper_case_globals)]
            mod #module {
                #body
                /// This executor's `/diagnostics` reporter.
                pub static NROS_CONTRACT_REPORTER: ::nros::contract::ContractReporter =
                    ::nros::contract::ContractReporter::new();
            }
        });
        let install = if hazards.is_empty() {
            quote! {
                unsafe {
                    ::nros::contract::install_contract_monitors(
                        __nros_exec,
                        #module::NROS_MONITORS,
                        #module::NROS_AGE_MONITORS,
                        &#module::NROS_CONTRACT_REPORTER,
                    )
                }
            }
        } else {
            // phase-462 W3b -- the hazard table indexes the two above, so it
            // is installed after them, on the same executor.
            quote! {
                unsafe {
                    let __nros_installed = ::nros::contract::install_contract_monitors(
                        __nros_exec,
                        #module::NROS_MONITORS,
                        #module::NROS_AGE_MONITORS,
                        &#module::NROS_CONTRACT_REPORTER,
                    );
                    ::nros::contract::install_contract_hazards(__nros_exec, #module::NROS_HAZARDS);
                    __nros_installed
                }
            }
        };
        // phase-462 W4 -- the mode variants of the two tables just installed.
        let install = if t_modes.is_empty() {
            install
        } else {
            quote! {
                (#install).and_then(|()| unsafe {
                    ::nros::contract::install_contract_modes(__nros_exec, #module::NROS_MODE_TABLES)
                })
            }
        };
        installs.push((member.clone(), install));
    }
    let dispatch = match multi_sched_task {
        None => {
            let (_, install) = &installs[0];
            quote! { #install }
        }
        Some(_) => {
            let arms = installs.iter().map(|(member, install)| {
                let (n, ns, g) = member.clone().unwrap_or_default();
                quote! {
                    if unsafe { &*(__nros_exec as *const ::nros::Executor<'static>) }
                        .group_active(#n, #ns, #g)
                    {
                        #install
                    } else
                }
            });
            // A sched task whose nodes carry no contract installs nothing.
            quote! { #( #arms )* { ::core::result::Result::Ok(()) } }
        }
    };
    let call = quote! {
        {
            let __nros_exec = runtime.runtime.executor_handle();
            let __nros_installed: ::core::result::Result<(), &'static str> = #dispatch;
            __nros_installed.map_err(|reason| {
                ::nros::__macro_support::nros_platform::RuntimeError::Capability {
                    name: "contract_monitors",
                    reason,
                }
            })?;
        }
    };
    // phase-462 W4 -- one id per mode, the same on every executor and road:
    // `::nros::monitor::request_mode(NROS_MODE_<NAME>)` asks for it.
    let mode_consts = modes.iter().enumerate().map(|(i, (name, _, _))| {
        let id = (i + 1) as u16;
        let ident = Ident::new(
            &format!(
                "NROS_MODE_{}",
                nros_orchestration_ir::mode_variants::mode_const_name(name)
            ),
            Span::call_site(),
        );
        let doc = format!("The contract's mode `{name}`: pass to `nros::monitor::request_mode`.");
        quote! {
            #[doc = #doc]
            #[allow(dead_code)]
            pub const #ident: u16 = #id;
        }
    });
    (quote! { #( #items )* #( #mode_consts )* }, call)
}

/// A sched task's `active_groups` filter, as the `&[(node, namespace, group)]`
/// literal every runner hands `Executor::set_active_groups`. ONE spelling, for
/// the `SchedTaskSpec` table and for the RTIC level runner (phase-562 W10).
fn sched_task_group_list_tokens(
    t: &nros_orchestration_ir::ResolvedSchedTask,
    node_namespaces: &BTreeMap<String, String>,
) -> proc_macro2::TokenStream {
    // issue 1172 — the group id alone was AMBIGUOUS, and this was the third
    // producer to drop the node: `map(|(_, g)| g)` threw the node name away
    // and then deduped, so two nodes declaring `ctrl` on different sched tasks
    // collapsed to one entry and the filter admitted both. The key is
    // `(node name, namespace, group)` now, which cannot collapse.
    //
    // The namespace comes from the same FQN split that builds each node's
    // `NodeIdentity`, so the filter names a node exactly as the node is
    // created — a filter keyed on a namespace the node does not have would
    // match nothing and the sched task would register nothing.
    let mut groups: Vec<(&str, &str, &str)> = t
        .members
        .iter()
        .map(|(node, g)| {
            let ns = node_namespaces
                .get(node.as_str())
                .map(String::as_str)
                .unwrap_or("/");
            (node.as_str(), ns, g.as_str())
        })
        .collect();
    groups.sort();
    groups.dedup();
    let groups = groups
        .into_iter()
        .map(|(n, ns, g)| quote! { (#n, #ns, #g) })
        .collect::<Vec<_>>();
    quote! { &[ #(#groups),* ] }
}

/// The AUTHORED sched task table for `rtos`: `execution.tasks` lowered to
/// `SchedTaskDef`s, with the contract's `miss.action` written in as each
/// sched task's `deadline_policy` -- the same lowering the CLI's entry plan
/// applies. Without the second step a Rust entry baked `None` for a level
/// whose contract named a reaction, and the executor ignored every deadline
/// miss.
fn authored_sched_tasks(
    model: &ros_launch_manifest_model::SystemModel,
    rtos: &str,
) -> Result<
    BTreeMap<String, nros_orchestration_ir::SchedTaskDef>,
    nros_orchestration_ir::violation_agreement::ViolationAgreementError,
> {
    let mut sched_tasks: BTreeMap<String, nros_orchestration_ir::SchedTaskDef> = model
        .execution
        .tasks
        .iter()
        .map(|(name, t)| {
            (
                name.clone(),
                nros_orchestration_ir::sched_task_from_model(t, rtos),
            )
        })
        .collect();
    nros_orchestration_ir::violation_agreement::apply_contract_deadline_policies(
        model,
        &mut sched_tasks,
    )?;
    Ok(sched_tasks)
}

fn sched_task_specs_tokens(
    table: &ResolvedSchedTaskTable,
    node_namespaces: &BTreeMap<String, String>,
) -> proc_macro2::TokenStream {
    let entries = table.sched_tasks.iter().map(|t| {
        let name = &t.name;
        let groups_ts = sched_task_group_list_tokens(t, node_namespaces);
        let priority = t.priority;
        let stack_bytes = t.stack_bytes.unwrap_or(0) as usize;
        let spin_period_us = t.spin_period_us.unwrap_or(1000);
        let opt_u32 = |v: Option<u32>| match v {
            Some(x) => quote! { Some(#x) },
            None => quote! { None },
        };
        let opt_i64 = |v: Option<i64>| match v {
            Some(x) => quote! { Some(#x) },
            None => quote! { None },
        };
        let opt_u64 = |v: Option<u64>| match v {
            Some(x) => quote! { Some(#x) },
            None => quote! { None },
        };
        let opt_str = |v: Option<&str>| match v {
            Some(x) => quote! { Some(#x) },
            None => quote! { None },
        };
        let core = opt_u32(t.core);
        let preempt_threshold = opt_i64(t.preempt_threshold);
        let time_slice_us = opt_u64(t.time_slice_us);
        let class = opt_str(t.class.as_deref());
        let period_us = opt_u64(t.period_us);
        let budget_us = opt_u64(t.budget_us);
        let deadline_us = opt_u64(t.deadline_us);
        let deadline_policy = opt_str(t.deadline_policy.as_deref());
        quote! {
            ::nros::__macro_support::nros_platform::SchedTaskSpec {
                name: #name,
                groups: #groups_ts,
                priority: #priority,
                stack_bytes: #stack_bytes,
                spin_period_us: #spin_period_us,
                core: #core,
                preempt_threshold: #preempt_threshold,
                time_slice_us: #time_slice_us,
                class: #class,
                period_us: #period_us,
                budget_us: #budget_us,
                deadline_us: #deadline_us,
                deadline_policy: #deadline_policy,
            }
        }
    });
    quote! { &[ #(#entries),* ] }
}

/// Map a board key from `[package.metadata.nros.entry] deploy = "X"` to the
/// tier-1 board crate's ZST type path.
///
/// The table is maintained in [`nros_orchestration_ir::board_path_for`]
/// (the single source of truth shared with the CLI codegen path). This
/// wrapper parses the returned string into a [`syn::Path`] for token
/// emission. Adding a new board requires editing the IR crate only.
fn board_path_for(deploy: &str) -> Option<SynPath> {
    let path_str = nros_orchestration_ir::board_path_for(deploy)?;
    syn::parse_str::<SynPath>(path_str).ok()
}

/// The keys [`board_path_for`] accepts, for the "unknown board" diagnostic.
///
/// Issue 1285 — DERIVED from `nros_orchestration_ir::BOARD_PATHS`, the table
/// the lookup itself reads. It was a hand-written list of eleven, which named
/// keys the lookup accepted and silently omitted eight it also accepted, so the
/// message could not be trusted as the answer to "what may I write here?".
fn known_boards_csv() -> String {
    nros_orchestration_ir::board_path_keys_csv()
}

/// Phase 244.D1 — does this deploy key name a pure bare-metal Cortex-M
/// direct-exec board? Such boards run `OwnedSpin` but, unlike the FreeRTOS /
/// rv-virt-threadx `target_os = "none"` boards (whose C runtime calls `main`),
/// have no C runtime — the reset vector needs a `#[cortex_m_rt::entry]`. The
/// macro keys the entry-emit shape off this. RTIC bare-metal boards are NOT
/// here: they route through the RTIC framework, which owns its own entry.
///
/// phase-517 W2 — DERIVED from the key's board ZST rather than a second list of
/// its spellings: every key [`board_path_for`] maps to the direct-exec
/// `Mps2An385` is this board, so a key added to `BOARD_PATHS`
/// (`mps2-an385-baremetal`) gets the entry shape with no edit here.
fn is_baremetal_cortexm_deploy(deploy: Option<&str>) -> bool {
    deploy.and_then(nros_orchestration_ir::board_path_for)
        == Some("::nros_board_mps2_an385::Mps2An385")
}

/// Issue 1759 — the `cfg` on the C-ABI `main(argc, argv)` arm.
///
/// That arm is for a board whose image is `#![no_std]` + `#![no_main]` on a
/// target WITH an OS: a C runtime (`crt0`, NuttX's task dispatch, glibc's
/// `__libc_start_main`) calls `main`, and libstd's `lang_start` is not there
/// to wrap a Rust one. Which boards that is was spelled `target_os = "nuttx"`,
/// i.e. "is this NuttX", and the question is "does this board's entry link
/// `std`" — the same fact [`hosted_std_scaffold_ts`] is gated on, and the one
/// the board descriptor's `entry_kind` states.
///
/// The two diverged on `threadx-linux`: a `board-run` image built for
/// `x86_64-unknown-linux-gnu`. `target_os = "linux"` is neither `"nuttx"` nor
/// `"none"`, so with the hosted `fn main()` gone (its entry no longer links
/// `std`) no arm defined `main` at all.
///
/// * `links_std == false` — every target that has an OS takes it. `none`
///   keeps its own arm (no `argc`/`argv`, or a reset vector), so the two
///   still never both apply.
/// * `links_std == true` — NuttX only, as before. That row is reached by an
///   UNKNOWN board (an out-of-tree one through `NROS_BOARD_FRAMEWORK` is
///   assumed hosted), and an out-of-tree NuttX board must keep the entry it
///   had.
fn c_runtime_main_cfg(links_std: bool) -> proc_macro2::TokenStream {
    if links_std {
        quote! { #[cfg(target_os = "nuttx")] }
    } else {
        quote! { #[cfg(not(target_os = "none"))] }
    }
}

/// Issue 1381 — THE ONE place `nros::main!` writes a `std` path.
///
/// Everything the OwnedSpin entry emits that names `std` lives here: the
/// env-driven bounded spin (`std::env`, `std::time`), its unbounded sibling,
/// and the hosted `fn main()` that reports a boot failure (`std::eprintln!`,
/// `std::process::exit`). `links_std == false` returns an EMPTY token stream,
/// so a `#![no_std]` entry never sees any of it.
///
/// Why not a `#[cfg]`, which is what this was: `#[cfg(not(any(target_os =
/// "none", target_os = "nuttx")))]` answers "is the TARGET hosted", and the
/// question is "does this CRATE have `std`". They differ exactly where issue
/// 1381 was measured — a `#![no_std]` bare-metal leaf built by a bare `cargo
/// build` that names no `--target` compiles for the host, takes the hosted arm,
/// and fails with `cannot find std in the crate root` pointing at the macro
/// call. The cfg stays on what IS emitted, because a hosted-main board (native,
/// `freertos-posix`) is still built for more than one OS.
///
/// Keeping it in one function is also what makes the rule checkable without a
/// build: `scripts/check-no-std-entry-emission.py` allows a `std::` path inside
/// a `quote!` only here, so a second emission site is a gate failure rather
/// than a leaf nobody can compile.
///
/// There is no `core`/`alloc` replacement for these: a wall clock, the process
/// environment and an exit status are libstd surfaces. The fix for a `no_std`
/// entry is not to spell them differently but not to emit them — an entry that
/// cannot link libstd has no hosted spin to configure and no process to exit.
fn hosted_std_scaffold_ts(links_std: bool) -> proc_macro2::TokenStream {
    if !links_std {
        return quote! {};
    }
    quote! {
        // `#[allow(dead_code)]` — the multi-sched-task `run_sched_tasks` entry path
        // (Phase 228.G) owns its own spin and never calls these, so they
        // are unused in that emit; harmless in the single-sched-task path.
        // RFC-0140 D11 (phase-581 W15): the spin controls are read by
        // `nros_env`'s one reader each, the same functions every other road
        // calls.
        // issue 0274 — unbounded hosted spin (`spin = "forever"` macro
        // arg / `NROS_ENTRY_SPIN_MS=forever` env). Runs until a spin error
        // or a termination signal: issue 1732 — the board's guard turns
        // SIGTERM / SIGINT into a flag, this returns `Ok`, and the board
        // closes the RMW session before the process exits.
        #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
        #[allow(dead_code)]
        fn __nros_hosted_spin_forever(
            runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>,
        ) -> ::core::result::Result<
            (),
            ::nros::__macro_support::nros_platform::RuntimeError,
        > {
            loop {
                if ::nros::__macro_support::nros_platform::termination::requested() {
                    return ::core::result::Result::Ok(());
                }
                // phase-521 W6 — the runtime's entry budget; a termination
                // posts the executor's wake object, so a long park ends on it.
                let budget = runtime.runtime.entry_spin_budget_ms();
                runtime
                    .runtime
                    .spin_once(budget)
                    .map_err(|_| ::nros::__macro_support::nros_platform::RuntimeError::Spin)?;
            }
        }

        // issue 1439 — the `spin = "forever"` arm. Unbounded unless the
        // environment names a POSITIVE budget, the same ladder the C and C++
        // funnels read: unset / `0` = run until signalled, `N` = bounded
        // external-observer run. Before this, `forever` ignored the variable,
        // so an entry could be either a production node or a test fixture but
        // never both — and the generated workspace entry is both.
        //
        // Census mode REPLACES the spin (the C++ funnel dumps and exits before
        // spinning): the board answers `NROS_CENSUS_OUT` where `setup`
        // returns, so an unbounded spin here would turn its refusal into a
        // census timeout.
        #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
        #[allow(dead_code)]
        fn __nros_hosted_spin_default_forever(
            runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>,
        ) -> ::core::result::Result<
            (),
            ::nros::__macro_support::nros_platform::RuntimeError,
        > {
            if ::nros::__macro_support::nros_env::path(
                &::nros::__macro_support::nros_env::NROS_CENSUS_OUT,
            )
            .is_some()
            {
                return ::core::result::Result::Ok(());
            }
            if ::nros::__macro_support::nros_env::entry_spin_ms().is_some() {
                return __nros_hosted_spin_if_requested(runtime);
            }
            __nros_hosted_spin_forever(runtime)
        }

        #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
        #[allow(dead_code)]
        fn __nros_hosted_spin_if_requested(
            runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>,
        ) -> ::core::result::Result<
            (),
            ::nros::__macro_support::nros_platform::RuntimeError,
        > {
            // issue 0274 — `NROS_ENTRY_SPIN_MS=forever` joins the numeric
            // values as an env-side unbounded opt-in.
            let total_ms = match ::nros::__macro_support::nros_env::entry_spin() {
                ::nros::__macro_support::nros_env::EntrySpin::Forever => {
                    return __nros_hosted_spin_forever(runtime);
                }
                ::nros::__macro_support::nros_env::EntrySpin::Unbounded => {
                    return ::core::result::Result::Ok(());
                }
                ::nros::__macro_support::nros_env::EntrySpin::Bounded(ms) => ms,
            };

            let step_ms = (::nros::__macro_support::nros_env::entry_spin_step_ms() as u64)
                .clamp(1, total_ms.max(1));
            let expect_messages =
                ::nros::__macro_support::nros_env::entry_expect_message_callbacks();
            let deadline = ::std::time::Instant::now()
                + ::std::time::Duration::from_millis(total_ms);

            loop {
                // issue 1732 — a termination signal ends a bounded spin too.
                if ::nros::__macro_support::nros_platform::termination::requested() {
                    return ::core::result::Result::Ok(());
                }
                runtime
                    .runtime
                    .spin_once(step_ms as u32)
                    .map_err(|_| ::nros::__macro_support::nros_platform::RuntimeError::Spin)?;

                let (callbacks, messages) = runtime.runtime.observed_callback_counts();
                if expect_messages > 0 && messages >= expect_messages {
                    ::std::println!(
                        "nros: hosted spin complete callbacks={callbacks} message_callbacks={messages}"
                    );
                    return ::core::result::Result::Ok(());
                }

                if ::std::time::Instant::now() >= deadline {
                    ::std::println!(
                        "nros: hosted spin complete callbacks={callbacks} message_callbacks={messages}"
                    );
                    if expect_messages > 0 {
                        return ::core::result::Result::Err(
                            ::nros::__macro_support::nros_platform::RuntimeError::Spin,
                        );
                    }
                    return ::core::result::Result::Ok(());
                }
            }
        }

        #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
        fn main() {
            if let ::core::result::Result::Err(e) = __nros_entry_run() {
                ::std::eprintln!("{}: {}", ::core::env!("CARGO_PKG_NAME"), e);
                ::std::process::exit(1);
            }
        }
    }
}

/// phase-562 W10 -- the single-level RTIC run task's body after the executor
/// opens: register every node, then `spin_once` and drain the signaled-callback
/// queue forever. Unchanged from before W10; a multi-level image takes
/// [`rtic_multi_level_tokens`] instead.
fn rtic_single_level_run_body(
    rtic_register_ts: &proc_macro2::TokenStream,
    rtic_consumer: &SynPath,
) -> proc_macro2::TokenStream {
    quote! {
                        // Phase 289 (#178) — wrap the executor in the SAME
                        // `ExecutorNodeRuntime` every owned-spin board uses and
                        // run each Node pkg's full `register()` (entities +
                        // tick registry + component table) against it.
                        let mut __nros_crt =
                            ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
                        {
                            let mut __nros_rt =
                                ::nros::__macro_support::nros_platform::RuntimeCtx::with_runtime(&mut __nros_crt);
                            #rtic_register_ts
                        }
                        // The board-side runtime owns the SPSC
                        // producer half. Today's collapse keeps it in
                        // `Local` for symmetry with the planned split
                        // — once `ExecutorNodeRuntime`-wrapped routing
                        // lands the runtime's `signal_callback` will
                        // be the producer-side bridge between executor
                        // callbacks and the SPSC consumer drained
                        // below.
                        let _runtime = &mut cx.local.runtime.0;
                        let mut consumer =
                            #rtic_consumer()
                                .expect("RTIC dispatch consumer take");
                        loop {
                            // Phase 289 — trait spin (`spin_once(ms)` +
                            // `run_ticks`), matching the owned-spin boards, so
                            // registered timers fire and service/action poll
                            // components tick.
                            //
                            // phase-521 W6 (RFC-0113 D2) — with the executor's
                            // budget: the park ends at the next deadline or on
                            // the RX task's interrupt. The dispatch queue below
                            // is filled only on this task (or in `#[init]`,
                            // before the loop), so it never waits out a park.
                            let __nros_budget =
                                ::nros::__macro_support::nros_platform::NodeDispatchRuntime::entry_spin_budget_ms(
                                    &__nros_crt,
                                );
                            let _ = ::nros::__macro_support::nros_platform::NodeDispatchRuntime::spin_once(
                                &mut __nros_crt,
                                __nros_budget,
                            );
                            // Phase 216 final dispatch wiring — drain
                            // every envelope the board's SPSC has
                            // queued this cycle and forward each one
                            // through `Executor::dispatch_callback`.
                            // Drain the board's signaled-callback queue
                            // into the component table. Callbacks normally
                            // run inline in the spin above; the queue's
                            // only producer is the board's
                            // `signal_callback` (issue 2161).
                            while let Some(envelope) = consumer.dequeue() {
                                let cb = envelope.into_inner();
                                // SAFETY: the board's `signal_callback` enqueues a
                                // `*mut CallbackCtx<'static>` (see the rtic board
                                // crates); single-core, drained on this task only.
                                let ctx = unsafe {
                                    &mut *(cb.ctx_ptr as *mut ::nros::CallbackCtx<'static>)
                                };
                                __nros_crt.dispatch_callback(cb.cb_id, ctx);
                            }
                        }
    }
}

/// phase-562 W10 -- the priorities an RTIC board's derived levels are
/// allocated from: the board type's shared RTIC facts
/// (`nros_orchestration_ir::priority_plan::RticBoard::priority_plan`), which
/// the CLI's entry plan derives out of too. `rtic_level_plan` checks the
/// derived table against the same two numbers.
fn rtic_priority_plan(spec: &RticBoardSpec) -> nros_orchestration_ir::priority_plan::PriorityPlan {
    spec.facts.priority_plan()
}

/// phase-562 W10 -- one derived level of an RTIC image.
struct RticLevel {
    /// The level's index, 0 the most urgent (`LevelCore`'s numbering).
    index: u8,
    /// Its RTIC software-task priority: 1 for the boot (least urgent) level.
    priority: u8,
    /// Its `active_groups` filter.
    groups: proc_macro2::TokenStream,
}

/// phase-562 W10 -- a multi-level RTIC image's levels.
struct RticLevelPlan {
    /// Most urgent first.
    levels: Vec<RticLevel>,
    /// The boot level's index: the least urgent, which keeps the transport
    /// and the executor's chores.
    boot: u8,
    /// The most urgent level's RTIC priority (the executor lock's ceiling).
    top: u8,
}

/// phase-562 W10 -- the derived sched tasks as RTIC levels, refused where the
/// board cannot run them.
///
/// Each level is one RTIC software task, and RTIC needs one dispatcher
/// interrupt per software-task priority, so the dispatcher count bounds the
/// level count; the hardware tasks sit one priority above the top level, so
/// the NVIC's priority count bounds it too. A board with no level wake
/// (`RticBoardEntry::arm_level_wake`) cannot wake a higher level for its
/// timers and runs single-level only.
fn rtic_level_plan(
    table: &ResolvedSchedTaskTable,
    node_namespaces: &BTreeMap<String, String>,
    dispatchers: usize,
    has_level_wake: bool,
    nvic_prio_bits: u8,
    board: &str,
) -> syn::Result<RticLevelPlan> {
    let err = |m: String| syn::Error::new(Span::call_site(), format!("nros::main!: {m}"));
    let mut tasks: Vec<&nros_orchestration_ir::ResolvedSchedTask> =
        table.sched_tasks.iter().collect();
    tasks.sort_by_key(|t| core::cmp::Reverse(t.priority));
    if tasks.windows(2).any(|w| w[0].priority == w[1].priority) {
        return Err(err(format!(
            "board `{board}` boots RTIC, which runs one software-task priority per level, and \
             two of this image's sched tasks derive the same priority; give them distinct \
             priorities or one sched task"
        )));
    }
    let k = tasks.len();
    if !has_level_wake {
        return Err(err(format!(
            "board `{board}` boots RTIC and has no level wake (`RticBoardEntry::arm_level_wake`), \
             so it runs one level only; this image derives {k}"
        )));
    }
    if k > dispatchers {
        return Err(err(format!(
            "board `{board}` boots RTIC with {dispatchers} dispatcher interrupt(s), one per \
             level, and this image derives {k} levels; collapse its sched tasks to at most \
             {dispatchers}, or give the board more dispatchers"
        )));
    }
    let priorities = 1usize << nvic_prio_bits;
    if k + 1 > priorities {
        return Err(err(format!(
            "board `{board}` boots RTIC with {priorities} NVIC priorities, and {k} levels plus \
             the hardware tasks above them need {}",
            k + 1
        )));
    }
    let levels: Vec<RticLevel> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| RticLevel {
            index: i as u8,
            priority: (k - i) as u8,
            groups: sched_task_group_list_tokens(t, node_namespaces),
        })
        .collect();
    Ok(RticLevelPlan {
        levels,
        boot: (k - 1) as u8,
        top: k as u8,
    })
}

/// phase-562 W10 -- a multi-level RTIC image: the items beside the app (the
/// runner static and each level's waiter), the tasks inside it (one software
/// task per non-boot level and the level-wake hardware task), and the boot
/// task's body.
///
/// A non-boot level RUNS TO COMPLETION: one band pass per wake, never a
/// blocking wait, since a high-priority task that blocked would starve every
/// level below it. Its waiter's `wake` spawns its task (an arrival in its
/// band), and the board one-shot armed at the earliest non-boot deadline
/// spawns it for its timers (`RunToCompletionLevels`).
fn rtic_multi_level_tokens(
    plan: &RticLevelPlan,
    level_wake_irq: Option<&Ident>,
    hw_priority: u8,
    register_calls: &[proc_macro2::TokenStream],
    rtic_consumer: &SynPath,
) -> (
    proc_macro2::TokenStream,
    proc_macro2::TokenStream,
    proc_macro2::TokenStream,
) {
    let entry = quote! { <__NrosBoard as ::nros::__macro_support::nros_platform::RticBoardEntry> };
    let k = plan.levels.len() as u8;
    let boot = plan.boot;
    let top = plan.top;
    let others: Vec<&RticLevel> = plan.levels.iter().filter(|l| l.index != boot).collect();
    let task_ident =
        |l: &RticLevel| Ident::new(&format!("__nros_level_{}", l.index), Span::call_site());
    let wake_fn =
        |l: &RticLevel| Ident::new(&format!("__nros_level_wake_{}", l.index), Span::call_site());
    let waiter = |l: &RticLevel| {
        Ident::new(
            &format!("__NROS_LEVEL_WAITER_{}", l.index),
            Span::call_site(),
        )
    };

    let waiter_items = others.iter().map(|l| {
        let (t, w, s) = (task_ident(l), wake_fn(l), waiter(l));
        quote! {
            unsafe extern "C" fn #w(_ctx: *mut ::core::ffi::c_void) {
                // Already pending is fine: one pass serves every wake. A
                // software task's `spawn` only pends its dispatcher, which is
                // interrupt-safe, so this one function is both the thread
                // wake and the interrupt wake (issue 2696).
                let _ = __nros_app::#t::spawn();
            }
            static #s: ::nros::levels::BandWaiter = unsafe {
                ::nros::levels::BandWaiter::new(#w, #w, __nros_level_wait, ::core::ptr::null_mut())
            };
        }
    });
    let items = quote! {
        static __NROS_LEVELS: ::nros::levels::RunToCompletionLevels =
            ::nros::levels::RunToCompletionLevels::new();
        // A level never waits: its pass returns, and a wake spawns it again.
        unsafe extern "C" fn __nros_level_wait(_ctx: *mut ::core::ffi::c_void, _us: u64) -> i32 {
            ::nros::levels::PARK_YIELDED as i32
        }
        #( #waiter_items )*
    };

    let level_tasks = others.iter().map(|l| {
        let t = task_ident(l);
        let idx = l.index;
        let prio = proc_macro2::Literal::u8_unsuffixed(l.priority);
        quote! {
            #[task(priority = #prio)]
            async fn #t(_cx: #t::Context) {
                // SAFETY: this task is the only caller for its level.
                unsafe { super::__NROS_LEVELS.pass(#idx, #entry::arm_level_wake) };
            }
        }
    });
    let due_spawns = others.iter().map(|l| {
        let t = task_ident(l);
        let idx = l.index;
        quote! {
            if super::__NROS_LEVELS.is_due(#idx, __nros_now) {
                let _ = #t::spawn();
                __nros_any = true;
            }
        }
    });
    let hw_priority = proc_macro2::Literal::u8_unsuffixed(hw_priority);
    let wake_task = match level_wake_irq {
        Some(irq) => quote! {
            /// The level wake: the board one-shot armed at the earliest
            /// non-boot deadline. It spawns the due levels; their passes
            /// re-arm it (re-arming here, before they ran, would fire again at
            /// once).
            #[task(binds = #irq, priority = #hw_priority)]
            fn __nros_level_wake(_cx: __nros_level_wake::Context) {
                #entry::on_level_wake_irq();
                let __nros_now = ::nros::time::now_us();
                let mut __nros_any = false;
                #( #due_spawns )*
                if !__nros_any {
                    super::__NROS_LEVELS.rearm(#entry::arm_level_wake);
                }
            }
        },
        None => quote! {},
    };
    let tasks = quote! { #( #level_tasks )* #wake_task };

    let boot_groups = plan
        .levels
        .iter()
        .find(|l| l.index == boot)
        .map(|l| l.groups.clone())
        .unwrap_or_else(|| quote! { &[] });
    let open_levels = others.iter().map(|l| {
        let (idx, groups, s) = (l.index, &l.groups, waiter(l));
        quote! {
            let __nros_worker = unsafe { __nros_core.open_level_with(#idx, ::core::option::Option::Some(&super::#s)) }
                .expect("nros::main!: an RTIC level did not open");
            unsafe {
                __nros_core.with_runtime(|__nros_crt| {
                    let _ = __nros_crt.executor_mut().set_active_groups(#groups);
                    let mut runtime = ::nros::__macro_support::nros_platform::RuntimeCtx::with_runtime(__nros_crt);
                    __nros_setup(&mut runtime)
                })
            }
            .expect("nros::main!: Node register failed on an RTIC level");
            super::__NROS_LEVELS.set_worker(#idx, __nros_worker);
        }
    });
    let first_spawns = others.iter().map(|l| {
        let t = task_ident(l);
        quote! { let _ = #t::spawn(); }
    });
    let body = quote! {
        let mut __nros_crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
        let _ = __nros_crt.executor_mut().set_active_groups(#boot_groups);
        if !#entry::level_lock_init(#top) {
            panic!("nros::main!: the RTIC board refused the executor lock for a multi-level image");
        }
        let __nros_setup = |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
            -> ::core::result::Result<(), ::nros::__macro_support::nros_platform::RuntimeError>
        {
            #( #register_calls )*
            ::core::result::Result::Ok(())
        };
        // SAFETY: the board's ceiling lock is recursive and identifies its
        // holder by priority level (`RticBoardEntry::level_lock`).
        let __nros_core = match unsafe {
            ::nros::levels::LevelCore::new(
                __nros_crt,
                #k,
                #boot,
                // The board's lock keeps its state in its own statics and
                // ignores this context, but the executor refuses a NULL one.
                ::core::ptr::addr_of!(super::__NROS_LEVELS)
                    .cast::<::core::ffi::c_void>()
                    .cast_mut(),
                #entry::level_lock,
                #entry::level_unlock,
                #entry::level_thread_id,
            )
        } {
            ::core::result::Result::Ok(c) => c,
            ::core::result::Result::Err(e) => {
                panic!("nros::main!: the RTIC level core refused: {:?}", e)
            }
        };
        unsafe {
            __nros_core.with_runtime(|__nros_crt| {
                let mut runtime = ::nros::__macro_support::nros_platform::RuntimeCtx::with_runtime(__nros_crt);
                __nros_setup(&mut runtime)
            })
        }
        .expect("nros::main!: Node register failed on the RTIC boot level");
        #( #open_levels )*
        // SAFETY: no level task has run yet; they are spawned below.
        let _ = unsafe { super::__NROS_LEVELS.install(__nros_core, #boot) };
        #( #first_spawns )*
        let mut consumer = #rtic_consumer().expect("RTIC dispatch consumer take");
        loop {
            // SAFETY: the boot level's own task.
            let __nros_budget = unsafe { __nros_core.entry_spin_budget() };
            let _ = unsafe { __nros_core.spin_boot_once(__nros_budget) };
            while let Some(envelope) = consumer.dequeue() {
                let cb = envelope.into_inner();
                // SAFETY: as on the single-level body: the board's
                // `signal_callback` enqueues a `*mut CallbackCtx<'static>`,
                // drained on this task only.
                let ctx = unsafe { &mut *(cb.ctx_ptr as *mut ::nros::CallbackCtx<'static>) };
                unsafe { __nros_core.with_runtime(|rt| rt.dispatch_callback(cb.cb_id, ctx)) };
            }
        }
    };
    (items, tasks, body)
}

struct RticBoardSpec {
    device_path: SynPath,
    dispatchers: Vec<Ident>,
    dispatch_consumer_path: SynPath,
    /// Phase 289 (#178) — interrupt ident of the board's periodic tick
    /// timer. The macro emits a `#[task(binds = <tick_irq>, priority = 2)]`
    /// hardware task calling `RticBoardEntry::on_tick()`; the board arms the
    /// timer in `init_hardware` and acknowledges it in `on_tick`. The tick's
    /// job is waking the `wfi` idle-yield inside `__nros_run`'s blocking
    /// connect/poll busy-waits (priority 2 so it preempts the priority-1 run
    /// task). `None` = no tick task emitted (board runs without wfi-yield).
    tick_irq: Option<Ident>,
    /// phase-521 W6 (RFC-0113 D4) — interrupt ident of the network link's
    /// receive line. The macro emits a `#[task(binds = <rx_irq>, priority =
    /// 2)]` hardware task calling `RticBoardEntry::on_rx_irq()`, so an
    /// arrival ends the run task's park. `None` = no RX task emitted.
    rx_irq: Option<Ident>,
    /// phase-562 W10 -- the board's level-wake one-shot interrupt
    /// (`RticBoardEntry::arm_level_wake`). `None` runs single-level only.
    level_wake_irq: Option<Ident>,
    /// phase-562 W10 -- `NVIC_PRIO_BITS`: RTIC priorities run 1..=2^bits.
    nvic_prio_bits: u8,
    /// The board type's shared RTIC facts (GitHub #6996), which the CLI reads
    /// too; `dispatchers` and `nvic_prio_bits` above are taken from them.
    facts: &'static nros_orchestration_ir::priority_plan::RticBoard,
}

/// The RTIC facts of an RTIC board TYPE (the canonical path
/// `nros_orchestration_ir::board_type_for` gives), so every board word that
/// reaches the type with `framework = "rtic"` (or the transitional RTIC board
/// word) gets one spec.
fn rtic_board_spec_for(board_type: &str) -> Option<RticBoardSpec> {
    // phase-562 W10 -- the dispatchers restate `RticBoardEntry::DISPATCHERS`
    // (an expansion cannot read a const of the crate it targets); the emitted
    // app asserts at compile time that the two agree, so they cannot drift.
    // GitHub #6996 -- they and the NVIC bits are the shared RTIC facts.
    let facts = nros_orchestration_ir::priority_plan::rtic_board(board_type)?;
    let (device, consumer, tick_irq, rx_irq, level_wake_irq) = match board_type {
        "::nros_board_mps2_an385::RticMps2An385" => (
            "mps2_an385_pac",
            // phase-337 W6.a — folded into `nros-board-mps2-an385`'s `rtic`
            // feature, which re-exports the queue accessors at the crate root.
            "::nros_board_mps2_an385::take_dispatch_consumer",
            // phase-521 W6 (RFC-0113 D2) — no periodic tick: it woke an idle
            // image every millisecond. The run task parks in the port's wake
            // object (a SysTick one-shot at the deadline) and the LAN9118 RX
            // interrupt below ends the park on an arrival. (The tick was the
            // dual timer, issue 1804: TIMER0 is the monotonic clock and
            // TIMER1 the sporadic-server timer.)
            None,
            Some("ETHERNET"),
            // phase-562 W10 -- the CMSDK dual timer's one-shot (the board's
            // `arm_level_wake`); NVIC 10.
            Some("DUALTIMER"),
        ),
        _ => return None,
    };
    Some(RticBoardSpec {
        device_path: syn::parse_str::<SynPath>(device).ok()?,
        dispatchers: facts
            .dispatchers
            .iter()
            .map(|name| Ident::new(name, Span::call_site()))
            .collect(),
        dispatch_consumer_path: syn::parse_str::<SynPath>(consumer).ok()?,
        tick_irq: tick_irq.map(|name: &str| Ident::new(name, Span::call_site())),
        rx_irq: rx_irq.map(|name: &str| Ident::new(name, Span::call_site())),
        level_wake_irq: level_wake_irq.map(|name: &str| Ident::new(name, Span::call_site())),
        nvic_prio_bits: facts.nvic_prio_bits,
        facts,
    })
}

/// Phase 216.B.3 — boot-framework dispatch for `nros::main!()`.
///
/// Distinct from [`board_path_for`] (which only resolves the board
/// crate ZST). Frameworks are orthogonal to RMW + platform: each
/// board crate carries its own
/// `[package.metadata.nros.board] framework = "<f>"` knob (consumed
/// by 216.D.1 `nros check`). The macro keys off the Entry pkg's
/// `deploy = "..."` value directly to avoid a fs round-trip into the
/// board crate's manifest at proc-macro expansion time; the long-term
/// spec reads the board's manifest, but the skeleton hardcodes the
/// table to match the `board_path_for` row above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framework {
    /// Board owns the spin loop (`BoardEntry::run`). Default for
    /// every board key not explicitly routed below.
    OwnedSpin,
    /// RTIC framework owns the spin loop. The macro emits a
    /// `#[rtic::app(...)]` module + `#[init]` body that delegates to
    /// `RticBoardEntry::init_hardware`.
    Rtic,
    /// Phase 225.P — Zephyr RTOS owns boot + `main`. The macro emits a
    /// `#[unsafe(no_mangle)] pub extern "C" fn rust_main()` staticlib
    /// export (consumed by `zephyr-lang-rust`'s `rust_cargo_application`)
    /// that gates on `ZephyrBoard::wait_link_up`, opens an `Executor`,
    /// wraps it in `ExecutorNodeRuntime`, registers each launch-named
    /// Node pkg, then spins — bounded on hosted `native_sim`, forever
    /// otherwise. There is NO `BoardEntry::run` (Zephyr forbids a Rust
    /// `fn main`).
    Zephyr,
}

// Phase 225.O follow-up (known-issue 0018) — NOTE on NuttX. NuttX does
// NOT get its own `Framework` variant: it rides `Framework::OwnedSpin`.
// The NuttX flat-build init task calls the board defconfig's
// `CONFIG_INIT_ENTRYPOINT="nros_nuttx_entry"`, which the board crate
// (`nros-board-nuttx-qemu`'s `entry.rs`) exports; it runs `nsh_initialize()` (virtio
// FDT discovery + network bringup) and then calls the Rust `main`
// lang-start symbol. OwnedSpin emits exactly that `fn main()` (NuttX is
// `target_os = "nuttx"`, the `not(target_os = "none")` hosted arm), which
// delegates to `<QemuArmVirt as BoardEntry>::run`. So no NuttX-specific
// emit is needed; emitting our own init entry would both collide with
// the board's and skip the critical `nsh_initialize()` network bringup.

/// Map a canonical framework NAME, or a platform entry shape, to the emit
/// shape (`nros_orchestration_ir::FRAMEWORKS` / `ENTRY_SHAPES`). `None` for a
/// name this macro has no branch for — the caller turns that into a compile
/// error rather than a silent `OwnedSpin`.
fn framework_from_name(name: &str) -> Option<Framework> {
    Some(match name {
        "owned-spin" => Framework::OwnedSpin,
        "rtic" => Framework::Rtic,
        // RFC-0112 D5 — an entry SHAPE the board's platform imposes, never a
        // framework an image names; `image_framework` hands it over only from
        // the board side.
        "zephyr" => Framework::Zephyr,
        _ => return None,
    })
}

/// Issue 0415 / RFC-0111 D3 — resolve the entry shape through the ONE
/// resolver, `nros_orchestration_ir::image_framework`, from the image's
/// `framework` (`declared`, read from `system.toml` by `leaf_system`) and the
/// BOARD's boot facts.
///
/// The board's facts come from (phase-562 W2, W3):
///
/// - The list: the board DESCRIPTOR's `frameworks` (`descriptor`, read from
///   the file the cargo road names as `NROS_BOARD_TOML`, which is the file
///   the CLI resolved the image's board to, so both read one list). Else
///   `NROS_BOARD_FRAMEWORK`, set by the Entry package's build script from an
///   OUT-OF-TREE board crate's `[package.metadata.nros.board] framework`
///   (`nros_build::emit_board_framework`), as a one-entry list (RFC-0111 D2).
///   Else the default.
/// - The entry shape: the board key's family (`nros_entry_lower`), held to
///   each descriptor's `entry_kind`; an out-of-tree board whose crate says
///   `framework = "zephyr"` states the shape the same way.
/// - `BoardBoot::for_key` applies the transitional `rtic-mps2-an385` row.
///
/// An UNKNOWN or RETIRED name is an error, never a fall-through (issue 0415:
/// a board declaring `framework = "embassy"` once got a plain `fn main()`).
fn try_framework_for(
    deploy: &str,
    declared: Option<&str>,
    descriptor: Option<&nros_orchestration_ir::DescriptorBoot>,
) -> Result<Framework, String> {
    const FROM_CRATE: &str = "(The value came from NROS_BOARD_FRAMEWORK, emitted by the Entry \
                              package's build script from the board crate's \
                              `[package.metadata.nros.board]`.)";
    let crate_fw = std::env::var("NROS_BOARD_FRAMEWORK")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let mut entry_shape = board_family_of(Some(deploy), descriptor)
        .and_then(nros_entry_lower::BoardFamily::entry_shape);
    let one: [&str; 1];
    let listed: Vec<&str> = descriptor
        .map(nros_orchestration_ir::DescriptorBoot::framework_list)
        .unwrap_or_default();
    let mut frameworks: &[&str] = &listed;
    if let Some(name) = crate_fw.as_deref() {
        if nros_orchestration_ir::ENTRY_SHAPES.contains(&name) {
            // The board decides the shape: its crate says so.
            entry_shape = Some(name);
        } else {
            if let Some(hint) = nros_orchestration_ir::retired_framework_hint(name) {
                return Err(format!(
                    "nros::main!: the board declares `framework = \"{name}\"`. {hint}. {FROM_CRATE}"
                ));
            }
            if let Some(reason) = nros_orchestration_ir::cpp_only_framework_reason(name) {
                return Err(format!(
                    "nros::main!: the board declares `framework = \"{name}\"`: {reason}. \
                     {FROM_CRATE}"
                ));
            }
            if !nros_orchestration_ir::is_known_framework(name) {
                return Err(format!(
                    "nros::main!: the board declares `framework = \"{name}\"`, which this \
                     version of nano-ros has no entry shape for. Known frameworks: {}. \
                     {FROM_CRATE}",
                    nros_orchestration_ir::FRAMEWORKS.join(", ")
                ));
            }
            // RFC-0111 D2 — a list the descriptor states is the board's
            // answer; the crate's one name stands in only when it states none.
            if listed.is_empty() {
                one = [name];
                frameworks = &one;
            }
        }
    }
    let board = nros_orchestration_ir::BoardBoot::for_key(deploy, frameworks, entry_shape);
    let name = nros_orchestration_ir::image_framework(declared, &board).map_err(|e| {
        let unread = if descriptor.is_none() && declared.is_some() {
            format!(
                " (No board descriptor reached this expansion: `{}` is unset, so the \
                 board's `frameworks` list was not read. `nros build` names it.)",
                nros_orchestration_ir::BOARD_DESCRIPTOR_ENV
            )
        } else {
            String::new()
        };
        format!("nros::main!: board `{deploy}`: {e}{unread}")
    })?;
    if let Some(reason) = nros_orchestration_ir::cpp_only_framework_reason(name) {
        return Err(format!("nros::main!: `framework = \"{name}\"`: {reason}"));
    }
    framework_from_name(name).ok_or_else(|| {
        format!(
            "nros::main!: internal — board `{deploy}` resolves framework `{name}`, which this \
             macro has no emit branch for"
        )
    })
}

/// The canonical framework name of an emit shape, which keys the
/// descriptor's per-framework `entry_types`. The Zephyr shape is no framework.
fn framework_name(fw: Framework) -> Option<&'static str> {
    match fw {
        Framework::OwnedSpin => Some("owned-spin"),
        Framework::Rtic => Some("rtic"),
        Framework::Zephyr => None,
    }
}

/// RFC-0111 D3 — the image's board descriptor, read from the file the cargo
/// road names as `NROS_BOARD_TOML`. `None` when unset (a plain `cargo build`
/// with no generated settings). The file joins `tracked`, so an edit to it
/// re-expands this macro. A set variable naming a file that will not read or
/// parse is an error, never a silent default.
fn read_board_descriptor(
    deploy: &str,
    tracked: &mut Vec<PathBuf>,
) -> Result<Option<nros_orchestration_ir::DescriptorBoot>, String> {
    let env = nros_orchestration_ir::BOARD_DESCRIPTOR_ENV;
    let Some(path) = entry_env(env)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("nros::main!: {env} = {}: {e}", path.display()))?;
    tracked.push(path.clone());
    nros_orchestration_ir::DescriptorBoot::read(&text, deploy)
        .map_err(|e| format!("nros::main!: {env} = {}: {e}", path.display()))
}

/// Sanitise a pkg name into a valid Rust crate ident. Cargo allows
/// `-` in pkg names; Rust idents don't. Matches the
/// `sanitize_pkg_name_for_symbol` rule the existing `nros::node!()`
/// macro uses, so the codegen + Entry-pkg sides round-trip.
fn pkg_to_crate_ident(pkg: &str) -> String {
    // phase-432 W2.4 — DELEGATES. This body and
    // `nros_cli_core::codegen::entry::sanitize_pkg` were character-for-
    // character identical, on the two producers of the same generated text,
    // with nothing asserting they agreed.
    nros_entry_lower::sanitize_pkg(pkg)
}

/// Render the per-node runtime bake — the block both Rust producers emit.
///
/// phase-432 W2.4 / RFC-0091 §7. `nros codegen entry`'s Rust renderer emits
/// this same block from the same [`LoweredNode`]s through a `.jinja` template;
/// the `entry_parity` tests below render the shared corpus with THIS function
/// and compare against that renderer's committed goldens, token for token.
/// That is the byte-diff `emit_rust.rs` has claimed since it was written.
///
/// **Every field is written unconditionally, empty included.** `runtime` is
/// reused across the nodes of one entry, so a node with no params must CLEAR
/// the previous node's rather than inherit them. Emitting an assignment only
/// when it has a value leaks state between nodes and still passes any "does
/// the output contain this value" test — which is why the parity corpus
/// carries a bare node.
///
/// Order is load-bearing too: the state is written BEFORE the `register` call
/// it configures. After it would configure the NEXT node, or nothing.
/// Issue 1943 -- `calls` (one per node of `nodes`, in order), each run only on a
/// sched task executor that admits one of the node's groups in `table`.
///
/// GitHub #6664 -- a node the table names no group for runs on the DEFAULT
/// task, the boot sched task (RFC-0150 S2.R5, `placement_of`), and its setup
/// logs that. It used to register on every sched task: each register call
/// installs the component in its class store, so the second install failed
/// the boot as an opaque `NodeRegister("<pkg>")`. Its guard asks whether this
/// executor is the boot task's: the boot task's first member is admitted only
/// there, and a boot task with no members is the wildcard, which admits a
/// group no node declares where a filtered task does not.
pub(crate) fn sched_task_guarded_register_calls(
    nodes: &[LoweredNode],
    calls: &[proc_macro2::TokenStream],
    table: &ResolvedSchedTaskTable,
) -> Vec<proc_macro2::TokenStream> {
    nodes
        .iter()
        .zip(calls)
        .map(|(node, call)| {
            // The Rust road states a node's name in its launch IDENTITY and
            // leaves `name` / `namespace` to the C-ABI packs (phase-494 W2).
            let (node_name, node_ns) = node
                .identity_pair()
                .unwrap_or((node.name.as_str(), node.namespace.as_str()));
            let mut groups: Vec<&str> = table
                .sched_tasks
                .iter()
                .flat_map(|t| &t.members)
                .filter(|(n, _)| n == node_name)
                .map(|(_, g)| g.as_str())
                .collect();
            groups.sort_unstable();
            groups.dedup();
            if groups.is_empty() {
                return default_task_guarded_call(nodes, node_name, call, table);
            }
            let name = LitStr::new(node_name, Span::call_site());
            let ns = LitStr::new(node_ns, Span::call_site());
            let gs = groups.iter().map(|g| LitStr::new(g, Span::call_site()));
            quote! {
                if {
                    let __nros_sched_task_exec = unsafe {
                        &*(runtime.runtime.executor_handle()
                            as *const ::nros::Executor<'static>)
                    };
                    false #( || __nros_sched_task_exec.group_active(#name, #ns, #gs) )*
                } {
                    #call
                }
            }
        })
        .collect()
}

/// GitHub #6664 -- the refusal for a node whose callback groups the table puts
/// on more than one sched task, or `None`.
pub(crate) fn split_node_refusal(table: &ResolvedSchedTaskTable) -> Option<String> {
    let split = table.group_split_nodes().into_iter().next()?;
    let node = split.node.as_str();
    let list = split.describe_bindings();
    Some(format!(
        "nros::main!: node `{node}` binds its callback groups to more than one sched task \
         ({list}). A Rust entry builds a node once on each task it runs on and cannot \
         dispatch one node's groups on different tasks, so the image would fail its boot.\n  \
         Give each group its own node (one node per task), or bind all of the node's groups \
         to one sched task in `[[component]] group_tasks`."
    ))
}

/// GitHub #6664 -- the register call of a node no sched task names, run only on
/// the boot sched task's executor (the default task, RFC-0150 S2.R5), with the
/// placement reported where it happens.
fn default_task_guarded_call(
    nodes: &[LoweredNode],
    node_name: &str,
    call: &proc_macro2::TokenStream,
    table: &ResolvedSchedTaskTable,
) -> proc_macro2::TokenStream {
    let Some(boot) = table.sched_tasks.first() else {
        return call.clone();
    };
    // The boot task's first member identifies its executor; with none, the
    // boot task is the wildcard and admits a group no node declares.
    let (probe_node, probe_ns, probe_group) = match boot.members.first() {
        Some((n, g)) => {
            let ns = nodes
                .iter()
                .find_map(|l| {
                    let (name, ns) = l
                        .identity_pair()
                        .unwrap_or((l.name.as_str(), l.namespace.as_str()));
                    (name == n).then(|| ns.to_string())
                })
                .unwrap_or_else(|| "/".to_string());
            (n.clone(), ns, g.clone())
        }
        None => (
            node_name.to_string(),
            "/".to_string(),
            "\u{0}nros-default-task".to_string(),
        ),
    };
    let (pn, pns, pg) = (
        LitStr::new(&probe_node, Span::call_site()),
        LitStr::new(&probe_ns, Span::call_site()),
        LitStr::new(&probe_group, Span::call_site()),
    );
    let note = LitStr::new(
        &format!(
            "nros: node `{node_name}` binds no callback group to a sched task, so it runs on \
             the default task `{}` (no task binding)",
            boot.name
        ),
        Span::call_site(),
    );
    quote! {
        if {
            let __nros_sched_task_exec = unsafe {
                &*(runtime.runtime.executor_handle()
                    as *const ::nros::Executor<'static>)
            };
            __nros_sched_task_exec.group_active(#pn, #pns, #pg)
        } {
            ::nros::log_info!(::nros::get_logger("nros"), #note);
            #call
        }
    }
}

/// phase-535 W6 — the node registration inside the RTIC run task, where
/// `__nros_rt` is the `RuntimeCtx` over the opened executor.
///
/// A launch-addressed entry (`launch =` / `model =`: a workspace image)
/// registers the LAUNCH's node set through the same `render_register_calls`
/// every other framework runs — params, remaps, QoS overrides and identity
/// included — inside a closure, because those calls propagate with `?` and
/// the RTIC task returns `()`. A self-contained leaf keeps its node-package
/// list (`framework_register_entity_calls`).
fn rtic_register_tokens(
    launch_addressed: bool,
    register_calls: &[proc_macro2::TokenStream],
    framework_register_entity_calls: &[proc_macro2::TokenStream],
) -> proc_macro2::TokenStream {
    if !launch_addressed {
        return quote! { #( #framework_register_entity_calls )* };
    }
    quote! {
        let __nros_register = |runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>|
            -> ::core::result::Result<(), ::nros::__macro_support::nros_platform::RuntimeError>
        {
            #( #register_calls )*
            ::core::result::Result::Ok(())
        };
        __nros_register(&mut __nros_rt)
            .expect("nros::main!: Node register failed on the RTIC entry");
    }
}

pub(crate) fn render_register_calls(nodes: &[LoweredNode]) -> Vec<proc_macro2::TokenStream> {
    nodes
        .iter()
        .map(|node| {
            let ident = Ident::new(&node.ident(), Span::call_site());
            // Phase 264 W4a — the node's baked launch `<param>` initials (a
            // promoted `&'static` slice), so its `register`/`init` observes
            // launch values via `ctx.param(name)` (RFC-0004 §10).
            let param_lits = node.params.iter().map(|(name, value)| {
                let n = LitStr::new(name, Span::call_site());
                let v = LitStr::new(value, Span::call_site());
                quote! { (#n, #v) }
            });
            // Phase 305 W3 (issue 0255) — `<remap from= to=/>` rules;
            // `ExecutorSink::create_entity` matches entity source names
            // against them (exact-FQN, first rule wins).
            let remap_lits = node.remaps.iter().map(|(from, to)| {
                let f = LitStr::new(from, Span::call_site());
                let t = LitStr::new(to, Span::call_site());
                quote! { (#f, #t) }
            });
            // Issue 0052 — the node's QoS-override table, in the same wire form
            // the C/C++ ABIs use.
            let qos_lits = node.qos_overrides.iter().map(|o| {
                let t = LitStr::new(&o.topic, Span::call_site());
                let (role, policy, value) = (o.role, o.policy, o.value);
                quote! { (#t, #role, #policy, #value) }
            });
            // Phase 268 W1 — `<node name= namespace=>` identity, which
            // `ExecutorSink::create_node` uses instead of the `NodeOptions`
            // default (RFC-0046). `None` in the self-bringup arm, so no
            // identity leaks between components.
            let identity_emit = match node.identity_pair() {
                Some((name, ns)) => {
                    let n = LitStr::new(name, Span::call_site());
                    let s = LitStr::new(ns, Span::call_site());
                    quote! {
                        runtime.node_identity = ::core::option::Option::Some((#n, #s));
                    }
                }
                None => quote! {
                    runtime.node_identity = ::core::option::Option::None;
                },
            };
            // phase-509 P5 (RFC-0108 D2) -- a ranked node's rank, seeded on
            // the executor before the node exists. Only a node with a launch
            // identity: without one the name it creates itself with is not
            // known here, and it keeps rank 0.
            let rank_seed = match (node.rank, node.identity_pair()) {
                (Some(rank), Some((name, ns))) => {
                    let n = LitStr::new(name, Span::call_site());
                    let s = LitStr::new(ns, Span::call_site());
                    quote! { ::nros::__macro::seed_node_rank(runtime, #n, #s, #rank)?; }
                }
                _ => quote! {},
            };
            quote! {
                runtime.params = &[ #( #param_lits ),* ];
                runtime.remaps = &[ #( #remap_lits ),* ];
                runtime.qos_overrides = &[ #( #qos_lits ),* ];
                #identity_emit
                #rank_seed
                ::#ident::register(runtime)?;
            }
        })
        .collect()
}

/// Silence the unused-import warning in proc_macro2 — Expr / ExprLit /
/// Lit are imported so future extensions (e.g. parsing
/// `args = vec![("k","v")]`) can reach them without re-importing.
#[allow(dead_code)]
fn _unused() {
    let _ = std::marker::PhantomData::<(Expr, ExprLit, Lit)>;
}

/// Phase 216.B.4 — parser-only unit tests for `custom_tasks = [...]`.
///
/// The full `cargo check`-driven round-trip (showing the RTIC splice
/// actually compiles against a board crate) rides the `qemu` lane's
/// mps2-an385 RTIC fixtures.
/// These tests pin the host-side syntax acceptance: the parser takes
/// `custom_tasks = [ident, ident, ...]` (and the empty `[]` form),
/// rejects malformed shapes, and round-trips ident order.
#[cfg(test)]
mod custom_tasks_parser_tests {
    use super::MainArgs;

    fn parse(src: &str) -> syn::Result<MainArgs> {
        syn::parse_str::<MainArgs>(src)
    }

    #[test]
    fn empty_list_is_accepted() {
        // `Some(vec![])` distinguishes "key supplied, list empty" from
        // "key not supplied" so the OwnedSpin misuse error
        // can still fire on `[]`.
        let parsed = parse("custom_tasks = []").expect("parse empty list");
        let tasks = parsed.custom_tasks.expect("custom_tasks set");
        assert!(tasks.is_empty(), "expected empty Vec, got {tasks:?}");
        assert!(parsed.custom_tasks_span.is_some(), "span captured");
    }

    #[test]
    fn single_ident_is_accepted() {
        let parsed = parse("custom_tasks = [adc_sample]").expect("parse single");
        let tasks = parsed.custom_tasks.expect("custom_tasks set");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].to_string(), "adc_sample");
    }

    #[test]
    fn multi_ident_round_trips_in_order() {
        let parsed =
            parse("custom_tasks = [adc_sample, ui_redraw, watchdog]").expect("parse multi");
        let names: Vec<String> = parsed
            .custom_tasks
            .expect("custom_tasks set")
            .into_iter()
            .map(|i| i.to_string())
            .collect();
        assert_eq!(names, vec!["adc_sample", "ui_redraw", "watchdog"]);
    }

    #[test]
    fn trailing_comma_is_accepted() {
        let parsed =
            parse("custom_tasks = [adc_sample, ui_redraw,]").expect("parse trailing comma");
        assert_eq!(parsed.custom_tasks.expect("set").len(), 2);
    }

    #[test]
    fn combines_with_other_args() {
        let parsed =
            parse("launch = \"demo_bringup\", custom_tasks = [foo, bar]").expect("parse combined");
        assert!(parsed.launch.is_some(), "launch parsed");
        assert_eq!(parsed.custom_tasks.expect("custom_tasks set").len(), 2);
    }

    /// phase-484 W8c — the retired Form 2 is a parse error naming the
    /// manifest key that replaced it, alone or beside other arguments.
    #[test]
    fn retired_board_arg_is_rejected_naming_the_metadata_key() {
        for src in [
            "board = ::nros_board_linux::LinuxBoard",
            "board = LinuxBoard, launch = \"demo_bringup\"",
        ] {
            let err = match parse(src) {
                Ok(_) => panic!("`{src}` must not parse"),
                Err(e) => e.to_string(),
            };
            assert!(err.contains("is retired"), "{err}");
            assert!(err.contains("[board.entry] type"), "{err}");
        }
    }

    #[test]
    fn string_literal_in_list_is_rejected() {
        let err = match parse("custom_tasks = [\"adc_sample\"]") {
            Ok(_) => panic!("string literals must not parse as idents"),
            Err(e) => e,
        };
        let msg = err.to_string();
        // syn's default ident-parse error contains "expected identifier"
        // — pin on that rather than the syn version-specific wording so
        // a syn bump doesn't tip the test.
        assert!(
            msg.contains("expected") && msg.contains("identifier"),
            "diagnostic should mention identifier, got: {msg}"
        );
    }

    #[test]
    fn missing_brackets_falls_back_to_path_branch() {
        // Without brackets the parser drops into the Path branch and
        // stores a `KvValue::Path`, which the `custom_tasks` arm
        // rejects with its diagnostic. Pin on the message contents.
        let err = match parse("custom_tasks = adc_sample") {
            Ok(_) => panic!("bare ident must not parse as a list"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("custom_tasks") && msg.contains("list of fn idents"),
            "diagnostic should mention custom_tasks list, got: {msg}"
        );
    }
}

/// Phase 305 W3 (issue 0255) — lower one model node's `<remap>` rules into the
/// `(from, to)` slice `nros::main!` bakes into `runtime.remaps` before that
/// node's `register` call. Order preserved (first match wins at runtime).
fn remap_bakes_for(inst: &ros_launch_manifest_model::NodeInstance) -> Vec<(String, String)> {
    inst.remaps
        .iter()
        .map(|r| (r.from.clone(), r.to.clone()))
        .collect()
}

#[cfg(test)]
mod remap_bake_tests {
    //! A model node carrying remaps produces the `(from, to)` bake slice in
    //! declaration order; a remap-free node bakes an empty slice (the
    //! `runtime.remaps = &[]` reset shape).
    use super::remap_bakes_for;

    fn node_from_model_yaml(yaml: &str) -> ros_launch_manifest_model::NodeInstance {
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(yaml)
            .expect("parse SystemModel yaml");
        model
            .structure
            .nodes
            .values()
            .next()
            .expect("one node in model")
            .clone()
    }

    #[test]
    fn model_remaps_produce_ordered_bakes() {
        let inst = node_from_model_yaml(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /filter:\n      scope: root\n      pkg: filter_pkg\n      exec: filter\n      remaps:\n        - from: \"~/input/points\"\n          to: /points_raw\n        - from: scan\n          to: scan_filtered\n",
        );
        assert_eq!(
            remap_bakes_for(&inst),
            vec![
                ("~/input/points".to_string(), "/points_raw".to_string()),
                ("scan".to_string(), "scan_filtered".to_string()),
            ]
        );
    }

    #[test]
    fn remap_free_node_bakes_empty() {
        let inst = node_from_model_yaml(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /filter:\n      scope: root\n      pkg: filter_pkg\n      exec: filter\n",
        );
        assert!(remap_bakes_for(&inst).is_empty());
    }
}

#[cfg(test)]
mod bridge_rmw_tests {
    use super::no_selection_error;

    /// RFC-0071 D11 — the macro names no backend. With no selection package
    /// to take the registration from, the entry fails to BUILD and the message
    /// names the fix; it never compiles into an image whose registry is empty.
    #[test]
    fn a_missing_selection_package_is_a_build_error_naming_the_fix() {
        let ts = no_selection_error("this bridge entry's backend registration").to_string();
        assert!(ts.contains("compile_error"), "{ts}");
        assert!(ts.contains("nros build"), "{ts}");
        assert!(ts.contains("_nros_derived"), "{ts}");
        assert!(ts.contains("nros configure"), "{ts}");
    }

    // GitHub #6791.
    /// The Rust road reads the image's kernel tick by the C/C++ roads' rule:
    /// the image named by `NROS_IMAGE` selects a `[timing]` profile held to
    /// its board. No image named, or none selected, is no tick; a profile for
    /// another board is refused, as `nros build` refuses it.
    #[test]
    fn the_entry_reads_its_images_kernel_tick() {
        let dir = std::env::temp_dir().join(format!("nros-macros-6791-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let toml = dir.join("system.toml");
        let write = |board: &str| {
            std::fs::write(
                &toml,
                format!(
                    "[image.zenoh]\nboard = \"linux\"\n\n\
                     [timing.profiles.p]\nboard = \"{board}\"\nsource = \"stated\"\n\
                     tick_us = 1000\ncontext_switch_us = 3\n\n\
                     [timing.select]\nzenoh = \"p\"\n"
                ),
            )
            .unwrap();
        };
        write("linux");
        assert_eq!(super::image_tick_us(&toml), Ok(None), "no image named");
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut().insert("NROS_IMAGE".into(), "zenoh".into());
        });
        assert_eq!(super::image_tick_us(&toml), Ok(Some(1_000)));
        write("mps2-an385");
        let err = super::image_tick_us(&toml).unwrap_err();
        assert!(err.contains("mps2-an385"), "{err}");
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut().insert("NROS_IMAGE".into(), "other".into());
        });
        assert_eq!(
            super::image_tick_us(&toml),
            Ok(None),
            "the image selects none"
        );
        super::ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// RFC-0071 D13 — an owned entry imports the macros from the adapter its
    /// manifest names, under either spelling; the new one wins.
    #[test]
    fn an_owned_entry_imports_from_its_adapter() {
        let dir = std::env::temp_dir().join(format!("nros-macros-adapter-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut()
                .insert("CARGO_PKG_NAME".into(), "demo_entry".into());
        });
        let write = |deps: &str| {
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"demo_entry\"\n\n[dependencies]\n{deps}"),
            )
            .unwrap();
        };
        write("demo_entry_nros_derived = { path = \"x\" }\n");
        let ts = super::registration_source(&dir)
            .expect("adapter")
            .to_string();
        assert!(ts.contains("use :: demo_entry_nros_derived ::"), "{ts}");
        write("demo_entry_nros_selection = { path = \"x\" }\n");
        let ts = super::registration_source(&dir)
            .expect("legacy")
            .to_string();
        assert!(ts.contains("use :: demo_entry_nros_selection ::"), "{ts}");
        write("");
        assert!(super::registration_source(&dir).is_none());
        std::fs::write(
            dir.join("src/main.rs"),
            "macro_rules! __nros_register_backends { () => {{}}; }\n",
        )
        .unwrap();
        assert!(
            super::registration_source(&dir)
                .expect("generated")
                .is_empty()
        );
        super::ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// GitHub #7666 -- a feature assert names how an entry someone wrote gets
    /// the feature: without the adapter dependency, the dependency itself,
    /// spelled for this package; with it, a stale adapter. Naming the feature
    /// by hand is offered either way.
    #[test]
    fn a_missing_feature_names_the_entrys_adapter_crate() {
        let dir = std::env::temp_dir().join(format!("nros-macros-remedy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            let mut m = m.borrow_mut();
            m.insert("CARGO_PKG_NAME".into(), "ap-sitl-entry".into());
            m.insert("CARGO_MANIFEST_DIR".into(), dir.display().to_string());
        });
        let write = |deps: &str| {
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"ap-sitl-entry\"\n\n[dependencies]\n{deps}"),
            )
            .unwrap();
        };
        write("nros = \"*\"\n");
        let missing = super::feature_remedy("param-services");
        assert!(
            missing.contains(
                "add `ap_sitl_entry_nros_derived = { path = \
                 \"<workspace>/generated/nros-derived/ap-sitl-entry\" }`"
            ),
            "{missing}"
        );
        assert!(missing.contains("`param-services`"), "{missing}");
        write("ap_sitl_entry_nros_derived = { path = \"x\" }\n");
        let stale = super::feature_remedy("param-services");
        assert!(stale.contains("run `nros configure`"), "{stale}");
        assert!(
            !stale.contains("add `ap_sitl_entry_nros_derived"),
            "{stale}"
        );
        super::ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every top-level `assert!` / `panic!` in `tokens` whose format string
    /// rustc would refuse, described. rustc reads the first message argument
    /// as a format string: a lone brace is an error, and each `{}` needs an
    /// argument after it.
    fn refused_format_strings(tokens: &proc_macro2::TokenStream) -> Vec<String> {
        use proc_macro2::{TokenStream, TokenTree};
        fn placeholders(fmt: &str) -> Result<usize, String> {
            let (mut n, mut chars) = (0, fmt.chars().peekable());
            while let Some(c) = chars.next() {
                match c {
                    '{' if chars.peek() == Some(&'{') => {
                        chars.next();
                    }
                    '}' if chars.peek() == Some(&'}') => {
                        chars.next();
                    }
                    '{' => {
                        if !chars.by_ref().any(|c| c == '}') {
                            return Err(format!("unclosed `{{` in {fmt:?}"));
                        }
                        n += 1;
                    }
                    '}' => return Err(format!("lone `}}` in {fmt:?}")),
                    _ => {}
                }
            }
            Ok(n)
        }
        fn walk(tokens: TokenStream, out: &mut Vec<String>) {
            let trees: Vec<TokenTree> = tokens.into_iter().collect();
            for (i, tree) in trees.iter().enumerate() {
                let TokenTree::Group(group) = tree else {
                    continue;
                };
                walk(group.stream(), out);
                if i < 2 {
                    continue;
                }
                let name = match (&trees[i - 2], &trees[i - 1]) {
                    (TokenTree::Ident(id), TokenTree::Punct(p)) if p.as_char() == '!' => {
                        id.to_string()
                    }
                    _ => continue,
                };
                let skip = match name.as_str() {
                    "assert" => 1,
                    "panic" => 0,
                    _ => continue,
                };
                let mut args: Vec<Vec<TokenTree>> = vec![Vec::new()];
                for t in group.stream() {
                    match &t {
                        TokenTree::Punct(p) if p.as_char() == ',' => args.push(Vec::new()),
                        _ => args.last_mut().unwrap().push(t),
                    }
                }
                args.retain(|a| !a.is_empty());
                let Some(message) = args.get(skip) else {
                    continue;
                };
                let lit: Result<syn::LitStr, _> = syn::parse2(message.iter().cloned().collect());
                let Ok(lit) = lit else {
                    out.push(format!("`{name}!` message is not a string literal"));
                    continue;
                };
                let given = args.len() - skip - 1;
                match placeholders(&lit.value()) {
                    Err(e) => out.push(format!("`{name}!`: {e}")),
                    Ok(n) if n != given => out.push(format!(
                        "`{name}!`: {n} placeholder(s), {given} argument(s), in {:?}",
                        lit.value()
                    )),
                    Ok(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(tokens.clone(), &mut out);
        out
    }

    /// GitHub #7670 -- a feature assert's message is a remedy, and the remedy
    /// for an entry with no adapter spells a TOML inline table, braces and
    /// all. Emitted as a lone `assert!` message it was a format string, and
    /// every scaffolded entry stopped compiling. Each assert built from
    /// `feature_remedy` must pass its text verbatim, on both arms.
    #[test]
    fn a_feature_asserts_remedy_is_never_read_as_a_format_string() {
        let dir = std::env::temp_dir().join(format!("nros-macros-fmt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            let mut m = m.borrow_mut();
            m.insert("CARGO_PKG_NAME".into(), "talker-entry".into());
            m.insert("CARGO_MANIFEST_DIR".into(), dir.display().to_string());
        });
        for deps in [
            "nros = \"*\"\n",
            "talker_entry_nros_derived = { path = \"x\" }\n",
        ] {
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"talker-entry\"\n\n[dependencies]\n{deps}"),
            )
            .unwrap();
            if deps.starts_with("nros ") {
                // The no-adapter remedy does carry braces, so this arm tests them.
                assert!(super::feature_remedy("lifecycle-services").contains("= { path ="));
            }
            let mut emitted = vec![super::lifecycle_feature_assert()];
            emitted.extend(
                nros_orchestration_ir::leaf_capabilities::LEAF_CAPABILITY_AXES
                    .iter()
                    .map(|axis| super::axis_assert_tokens(axis, "this system declares it")),
            );
            for tokens in &emitted {
                let refused = refused_format_strings(tokens);
                assert!(refused.is_empty(), "{refused:?}\nin: {tokens}");
            }
        }
        super::ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// RFC-0071 D15 (amended rulings 1 and 4) — the ordinary arms call
    /// `__nros_register_backends!(image)` only when the registration source
    /// defines that arm; an entry with no arm, or no source at all, gets
    /// nothing (the board registers).
    #[test]
    fn the_image_arm_is_called_only_where_it_is_defined() {
        let dir = std::env::temp_dir().join(format!("nros-macros-d15-{}", std::process::id()));
        let adapter = dir.join("adapter");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(adapter.join("src")).unwrap();
        super::ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut()
                .insert("CARGO_PKG_NAME".into(), "demo_entry".into());
        });
        let manifest = |deps: &str| {
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"demo_entry\"\n\n[dependencies]\n{deps}"),
            )
            .unwrap();
        };
        let call = || super::image_registration_call(&dir).to_string();

        // A hand-written entry with no registration source: nothing.
        manifest("");
        std::fs::write(dir.join("src/main.rs"), "nros::main!(launch = \"b\");\n").unwrap();
        assert!(call().is_empty(), "{}", call());

        // A generated entry: its own macros, with and without the arm.
        std::fs::write(
            dir.join("src/main.rs"),
            "macro_rules! __nros_register_backends { () => {{}}; }\nnros::main!(launch = \"b\");\n",
        )
        .unwrap();
        assert!(call().is_empty(), "no arm, no call: {}", call());
        std::fs::write(
            dir.join("src/main.rs"),
            "macro_rules! __nros_register_backends {\n    (image) => {{ let _ = ::acme_rmw::register(); }};\n    () => {{}};\n}\nnros::main!(launch = \"b\");\n",
        )
        .unwrap();
        let ts = call();
        assert!(ts.contains("__nros_register_backends ! (image)"), "{ts}");
        assert!(
            !ts.contains("use"),
            "a generated entry imports nothing: {ts}"
        );

        // An owned entry: the adapter's macros, imported, when they carry it.
        std::fs::write(dir.join("src/main.rs"), "nros::main!(launch = \"b\");\n").unwrap();
        manifest("demo_entry_nros_derived = { path = \"adapter\" }\n");
        std::fs::write(
            adapter.join("src/lib.rs"),
            "#[macro_export]\nmacro_rules! __nros_register_backends { () => {{}}; }\n",
        )
        .unwrap();
        assert!(call().is_empty(), "adapter without the arm: {}", call());
        std::fs::write(
            adapter.join("src/lib.rs"),
            "#[macro_export]\nmacro_rules! __nros_register_backends {\n    (image) => {{ let _ = $crate::__nros_backend_acme_rmw::register(); }};\n    () => {{}};\n}\n",
        )
        .unwrap();
        let ts = call();
        assert!(
            ts.contains("use :: demo_entry_nros_derived :: __nros_register_backends"),
            "{ts}"
        );
        assert!(ts.contains("__nros_register_backends ! (image)"), "{ts}");

        super::ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// RFC-0071 D13 — the macros a generated entry defines in its own source
    /// are found; an entry without them is not.
    #[test]
    fn a_generated_entry_defines_its_registration_in_its_source() {
        let dir = std::env::temp_dir().join(format!("nros-macros-d13-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "nros::main!(launch = \"b\");\n").unwrap();
        assert!(!super::entry_defines_registration(&dir));
        std::fs::write(
            dir.join("src/main.rs"),
            "macro_rules! __nros_register_backends { () => {{}}; }\nnros::main!(launch = \"b\");\n",
        )
        .unwrap();
        assert!(super::entry_defines_registration(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod entry_sizing_tests {
    //! `[package.metadata.nros.entry] max_callbacks` parsing that drives the
    //! macro's `run_with_deploy_sized` emit.
    use super::read_entry_executor_sizing;
    use std::io::Write;

    /// The manifest, and the scratch that holds it: keep both for the test.
    fn write_tmp(name: &str, body: &str) -> (crate::test_scratch::Scratch, std::path::PathBuf) {
        let dir = crate::test_scratch::Scratch::new(&format!("entry-sizing-{name}"));
        let p = dir.join("Cargo.toml");
        std::fs::File::create(&p)
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        (dir, p)
    }

    #[test]
    fn absent_max_callbacks_is_none() {
        // No knob → macro emits the default `run_with_deploy` (byte-identical).
        let (_dir, p) = write_tmp(
            "absent",
            "[package.metadata.nros.entry]\ndeploy = \"native\"\n",
        );
        assert_eq!(read_entry_executor_sizing(&p), None);
    }

    #[test]
    fn max_callbacks_only_defaults_sc_to_zero() {
        // `0` sched-contexts means "board uses the build default".
        let (_dir, p) = write_tmp(
            "cbs_only",
            "[package.metadata.nros.entry]\nmax_callbacks = 12\n",
        );
        assert_eq!(read_entry_executor_sizing(&p), Some((12, 0)));
    }

    #[test]
    fn max_callbacks_and_sched_contexts() {
        let (_dir, p) = write_tmp(
            "both",
            "[package.metadata.nros.entry]\nmax_callbacks = 8\nmax_sched_contexts = 5\n",
        );
        assert_eq!(read_entry_executor_sizing(&p), Some((8, 5)));
    }

    #[test]
    fn nonpositive_max_callbacks_is_none() {
        let (_dir, p) = write_tmp("zero", "[package.metadata.nros.entry]\nmax_callbacks = 0\n");
        assert_eq!(read_entry_executor_sizing(&p), None);
    }
}

#[cfg(test)]
mod derived_sizing_tests {
    //! The sizing the entry emits is DERIVED from the model's entity count
    //! when the entry declares none, and an over-capacity model fails the
    //! bake loudly instead of dying at boot on `code=-6 Full`.
    use super::{EntrySizing, executor_capacity_assert, executor_sizing_for};

    #[test]
    fn no_model_wiring_keeps_the_build_default() {
        // Any in-tree example model with no contract beside its launch file
        // (109 of 114 on 2026-09-06, issue 0973): no wiring ⇒ nothing to
        // derive ⇒ the pre-0257 unsized `run_with_deploy` emit.
        assert_eq!(
            executor_sizing_for(None, 0).unwrap(),
            EntrySizing::BuildDefault
        );
    }

    #[test]
    fn small_model_stays_on_the_build_default() {
        // 1 entity derives 3 — below the build default 4, so still no sized emit.
        assert_eq!(
            executor_sizing_for(None, 1).unwrap(),
            EntrySizing::BuildDefault
        );
    }

    #[test]
    fn fat_model_derives_a_sizing() {
        // The issue's 3-node workspace: 9 entities ⇒ 9 + 25 % = 12 slots.
        assert_eq!(
            executor_sizing_for(None, 9).unwrap(),
            EntrySizing::Derived(12)
        );
    }

    #[test]
    fn declared_sizing_wins_over_the_derivation() {
        // The author may know about timers the model cannot see.
        assert_eq!(
            executor_sizing_for(Some((32, 4)), 9).unwrap(),
            EntrySizing::Declared(32, 4)
        );
    }

    #[test]
    fn declared_sizing_below_the_model_count_fails_the_bake() {
        let err = executor_sizing_for(Some((4, 0)), 9)
            .expect_err("9 entities do not fit a declared 4")
            .to_string();
        assert!(err.contains("registers 9 callback entities"), "got: {err}");
        assert!(err.contains("max_callbacks = 4"), "got: {err}");
        assert!(err.contains("at least 12"), "got: {err}");
        assert!(!err.contains("0257"), "no tracker id in user text: {err}");
    }

    #[test]
    fn firmware_board_gets_a_const_capacity_assert() {
        // Zephyr ignores the emitted sizing → the only warning available is a
        // const check against the compiled `MAX_CBS`.
        let tokens = executor_capacity_assert(9, Some("zephyr"), EntrySizing::Derived(12));
        // It is spliced at item position in the expansion — it must parse there.
        syn::parse2::<syn::File>(tokens.clone()).expect("assert parses as an item");
        let ts = tokens.to_string();
        assert!(ts.contains("EXECUTOR_MAX_CBS"), "got: {ts}");
        // Issue 2332 -- the remedy is the system.toml knob, never a
        // generated `.cargo/config.toml`, and it names no tracker id.
        assert!(ts.contains("knobs.executor"), "got: {ts}");
        assert!(ts.contains("max_cbs = 12"), "got: {ts}");
        assert!(!ts.contains("cargo/config.toml"), "got: {ts}");
        assert!(!ts.contains("0257"), "got: {ts}");
    }

    #[test]
    fn hosted_board_and_countless_models_emit_no_assert() {
        // posix honors the emitted sizing (which covers the count by
        // construction); a wiring-free model has nothing to assert; an
        // explicit `board = <Zst>` has no key to classify.
        assert!(executor_capacity_assert(9, Some("linux"), EntrySizing::Derived(12)).is_empty());
        assert!(executor_capacity_assert(0, Some("zephyr"), EntrySizing::BuildDefault).is_empty());
        assert!(executor_capacity_assert(9, None, EntrySizing::BuildDefault).is_empty());
    }

    /// Issue 0052 — `qos_overrides.<topic>.<role>.<policy>` params decompose into
    /// the primitive codes `RuntimeCtx::qos_overrides` carries, using the same
    /// numbering as `nros_cpp_qos_override_t` and the CLI's C/C++ emitters.
    #[test]
    fn qos_override_params_decompose_into_codes() {
        let params = [
            (
                "qos_overrides./chatter.publisher.reliability".to_string(),
                "best_effort".to_string(),
            ),
            (
                "qos_overrides./chatter.subscription.depth".to_string(),
                "7".to_string(),
            ),
            (
                "qos_overrides./img.publisher.durability".to_string(),
                "transient_local".to_string(),
            ),
            ("use_sim_time".to_string(), "true".to_string()),
        ];
        let got: Vec<(String, u8, u8, u32)> = nros_orchestration_ir::qos_override::lower_all(
            params
                .iter()
                .map(|(k, v): &(String, String)| (k.as_str(), v.as_str())),
        )
        .expect("lower")
        .into_iter()
        .map(|o| (o.topic, o.role, o.policy, o.value))
        .collect();
        assert_eq!(
            got,
            vec![
                ("/chatter".to_string(), 0u8, 0u8, 0u32),
                ("/chatter".to_string(), 1, 3, 7),
                ("/img".to_string(), 0, 1, 1),
            ]
        );
    }

    /// Issue 0303 — an unusable override is REJECTED, not skipped. Each of
    /// these used to vanish from the bake with no diagnostic, leaving the image
    /// with different delivery semantics than the model declared.
    #[test]
    fn unusable_qos_override_params_are_rejected() {
        for (name, value) in [
            // Unknown role (`listener` is not a ROS role).
            ("qos_overrides./t.listener.reliability", "reliable"),
            // Unknown policy.
            ("qos_overrides./t.publisher.bandwidth", "10"),
            // Right policy, unparseable value.
            ("qos_overrides./t.publisher.depth", "lots"),
            // Prefix present, shape wrong.
            ("qos_overrides.", "x"),
        ] {
            let e =
                nros_orchestration_ir::qos_override::lower(name, value).expect_err("must reject");
            assert!(e.to_string().contains(name), "{e}");
        }
    }

    /// The policies issue 0303 ADDED lower rather than being dropped —
    /// `lifespan` here was previously an "unrecognised policy" in this very
    /// test, which is what made the gap easy to miss. Spelled in nanoseconds
    /// and baked in milliseconds since issue 1855.
    #[test]
    fn the_duration_policies_lower() {
        use nros_orchestration_ir::qos_override::{lower, policy};
        for (name, value, expect_policy, expect_value) in [
            (
                "qos_overrides./t.publisher.deadline",
                "100000000",
                policy::DEADLINE,
                100u32,
            ),
            (
                "qos_overrides./t.publisher.lifespan",
                "10000000",
                policy::LIFESPAN,
                10,
            ),
            (
                "qos_overrides./t.publisher.liveliness_lease_duration",
                "500000000",
                policy::LIVELINESS_LEASE,
                500,
            ),
        ] {
            let got = lower(name, value).expect("lowers").expect("is an override");
            assert_eq!(
                (got.policy, got.value),
                (expect_policy, expect_value),
                "{name}"
            );
        }
    }
}

#[cfg(test)]
mod framework_ssot_tests {
    use super::*;

    /// Issue 0415 — the shared framework vocabulary and this macro's emit
    /// shapes must stay in step. If `nros-orchestration-ir` gains a framework
    /// and the macro grows no branch for it, a board declaring it would hit the
    /// "no entry shape" error at expansion — better caught here.
    #[test]
    fn every_declared_framework_has_an_emit_shape() {
        for name in nros_orchestration_ir::FRAMEWORKS {
            // phase-521 W8 (RFC-0113 D9) — a C++-only framework (PX4) has no
            // Rust shape on purpose, and must NOT grow one by accident.
            if nros_orchestration_ir::cpp_only_framework_reason(name).is_some() {
                assert!(
                    framework_from_name(name).is_none(),
                    "`{name}` is C++-only (CPP_ONLY_FRAMEWORKS) but this macro maps it"
                );
                continue;
            }
            assert!(
                framework_from_name(name).is_some(),
                "`{name}` is in nros_orchestration_ir::FRAMEWORKS but this macro \
                 has no emit branch for it"
            );
        }
    }

    /// …and the reverse: a name the macro accepts but the vocabulary does not
    /// declare could never be produced by a board, so it would be dead emit.
    /// `zephyr` is declared as an entry SHAPE (RFC-0112 D5), not a framework.
    #[test]
    fn the_macro_accepts_no_framework_outside_the_vocabulary() {
        for name in ["owned-spin", "rtic"] {
            assert!(
                nros_orchestration_ir::is_known_framework(name),
                "the macro maps `{name}` but the shared vocabulary does not declare it"
            );
        }
        for shape in nros_orchestration_ir::ENTRY_SHAPES {
            assert!(
                framework_from_name(shape).is_some(),
                "`{shape}` is an entry shape with no emit branch"
            );
        }
        assert!(!nros_orchestration_ir::is_known_framework("zephyr"));
        assert!(framework_from_name("not-a-framework").is_none());
    }

    /// Every in-tree board key must resolve to a framework this macro emits,
    /// with no build-script route — and the Zephyr keys to the Zephyr shape,
    /// the RTIC word to RTIC (phase-562 W2: the board decides, through
    /// `image_framework`).
    #[test]
    fn in_tree_board_keys_resolve_to_an_emit_shape() {
        let _env = super::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for key in nros_orchestration_ir::board_path_keys() {
            let fw = try_framework_for(key, None, None)
                .unwrap_or_else(|e| panic!("board key `{key}` resolves no emit shape: {e}"));
            let want = match nros_entry_lower::entry_shape_for_key(key) {
                Some("zephyr") => Framework::Zephyr,
                Some(other) => panic!("`{key}`: unexpected shape `{other}`"),
                None if key == "rtic-mps2-an385" => Framework::Rtic,
                None => Framework::OwnedSpin,
            };
            assert!(
                std::mem::discriminant(&fw) == std::mem::discriminant(&want),
                "board key `{key}` resolved the wrong emit shape"
            );
        }
    }

    /// RFC-0112 D5 (phase-562 W8) — an image that writes `framework =
    /// "zephyr"` is refused saying the board decides it; on a Zephyr board an
    /// image that writes nothing still gets the Zephyr shape.
    #[test]
    fn an_image_naming_zephyr_is_refused_and_the_board_still_decides() {
        let _env = super::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let err = try_framework_for("zephyr", Some("zephyr"), None).unwrap_err();
        assert!(err.contains("decides"), "{err}");
        let err = try_framework_for("linux", Some("zephyr"), None).unwrap_err();
        assert!(err.contains("the board decides"), "{err}");
        assert!(matches!(
            try_framework_for("zephyr", None, None),
            Ok(Framework::Zephyr)
        ));
        assert!(matches!(
            try_framework_for("rtic-mps2-an385", None, None),
            Ok(Framework::Rtic)
        ));
        let err = try_framework_for("mps2-an385-baremetal", Some("rtic"), None).unwrap_err();
        assert!(err.contains("It boots: owned-spin"), "{err}");
        assert!(err.contains("NROS_BOARD_TOML` is unset"), "{err}");
    }

    /// RFC-0111 D2 (phase-562 W3) — the list comes from the board's
    /// descriptor: with `frameworks = ["owned-spin", "rtic"]` an absent
    /// `framework` is direct-exec and `framework = "rtic"` is RTIC; a
    /// framework outside the list is refused naming it.
    /// Issue 3049 — `family_for_platform` (what an out-of-tree board's
    /// descriptor answers through) and `BOARD_KEYS` (what an in-tree key
    /// answers through) are two tables; every in-tree descriptor holds them
    /// together: its `platform` names the family its keys have.
    #[test]
    fn every_in_tree_descriptor_platform_agrees_with_its_key_family() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../boards");
        let mut checked = 0;
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name()
                        .is_some_and(|n| n != "examples" && n != "target")
                    {
                        stack.push(p);
                    }
                } else if p.file_name().is_some_and(|n| n == "nros-board.toml") {
                    let doc: toml::Table =
                        toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
                    for b in doc
                        .get("board")
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                    {
                        let Some(platform) = b.get("platform").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        for name in b
                            .get("names")
                            .and_then(|v| v.as_array())
                            .into_iter()
                            .flatten()
                        {
                            let Ok(family) = nros_entry_lower::board_family(name.as_str().unwrap())
                            else {
                                continue;
                            };
                            assert_eq!(
                                nros_entry_lower::family_for_platform(platform),
                                Some(family),
                                "{}: board `{}` has platform `{platform}`",
                                p.display(),
                                name
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 10, "only {checked} in-tree board name(s) checked");
    }

    /// Issue 3049 — an OUT-OF-TREE board (a key no in-tree table knows)
    /// whose descriptor states `platform = "zephyr"` gets the Zephyr entry
    /// shape and the Zephyr sched-task sub-table, as an in-tree Zephyr board
    /// does. Without the descriptor it gets neither: the key alone says
    /// nothing, which is the defect.
    #[test]
    fn an_out_of_tree_zephyr_descriptor_decides_the_entry_shape() {
        let _env = super::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let key = "my-out-of-tree-zephyr-board";
        assert!(
            nros_entry_lower::board_family(key).is_err(),
            "`{key}` must be out of tree"
        );
        let zephyr = nros_orchestration_ir::DescriptorBoot {
            platform: Some("zephyr".into()),
            ..Default::default()
        };
        assert!(matches!(
            try_framework_for(key, None, Some(&zephyr)),
            Ok(Framework::Zephyr)
        ));
        assert_eq!(
            super::derive_target_rtos(Some(key), super::board_family_of(Some(key), Some(&zephyr))),
            nros_entry_lower::BoardFamily::Zephyr.sched_task_rtos_key()
        );
        assert!(!matches!(
            try_framework_for(key, None, None),
            Ok(Framework::Zephyr)
        ));
    }

    #[test]
    fn the_descriptors_framework_list_decides_for_an_in_tree_board() {
        let _env = super::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mps2 = nros_orchestration_ir::DescriptorBoot {
            frameworks: vec!["owned-spin".into(), "rtic".into()],
            ..Default::default()
        };
        let d = Some(&mps2);
        assert_eq!(
            try_framework_for("mps2-an385-baremetal", None, d),
            Ok(Framework::OwnedSpin)
        );
        assert_eq!(
            try_framework_for("mps2-an385-baremetal", Some("rtic"), d),
            Ok(Framework::Rtic)
        );
        let err = try_framework_for("mps2-an385-baremetal", Some("px4"), d).unwrap_err();
        assert!(err.contains("It boots: owned-spin, rtic"), "{err}");
        // The transitional word keeps meaning RTIC, whatever the list says.
        assert_eq!(
            try_framework_for("rtic-mps2-an385", None, d),
            Ok(Framework::Rtic)
        );
    }

    /// The regression 0415 names: an unknown framework must be an ERROR, not a
    /// silent fall-through to `OwnedSpin` (an image that links and does nothing
    /// the framework was for).
    #[test]
    fn an_unknown_framework_is_an_error_not_owned_spin() {
        // Issue 1766 — tests run on parallel threads, and `build_main` (the
        // leaf-axis tests) reads this variable too, so it is set under the
        // crate's one env lock rather than on a "single-threaded" assumption.
        let _env = super::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // SAFETY: every reader of the variable in this crate's tests holds
        // `TEST_ENV_LOCK`; the var is removed below.
        unsafe { std::env::set_var("NROS_BOARD_FRAMEWORK", "embasy") };
        let err = try_framework_for("linux", None, None).unwrap_err();
        assert!(
            err.contains("embasy"),
            "the error must name the bad value: {err}"
        );
        assert!(err.contains("rtic"), "and list the known ones: {err}");

        // Issue 2134 — a RETIRED name is refused with its reason, not as a
        // typo; the reason is words and an alternative, no id (issue 2547).
        unsafe { std::env::set_var("NROS_BOARD_FRAMEWORK", "embassy") };
        let err = try_framework_for("linux", None, None).unwrap_err();
        assert!(
            err.contains("no longer an `nros::main!` framework")
                && err.contains("spin_some")
                && !err.contains("issue "),
            "a retired framework names the reason and the alternative: {err}"
        );
        unsafe { std::env::remove_var("NROS_BOARD_FRAMEWORK") };
    }

    /// Issue 1381 — the `std`-naming scaffold is emitted for a hosted board and
    /// for NO other, and the composition the entry point uses is the one tested.
    ///
    /// Asserting on the TOKEN STREAM rather than on the boolean: the boolean is
    /// what the emitter reads, but the property that matters to a `#![no_std]`
    /// leaf is that no `std` token reaches it. A refactor that keeps the flag
    /// and emits the tokens anyway passes a flag test and fails this one.
    #[test]
    fn only_a_board_whose_entry_links_std_gets_the_std_scaffold() {
        let mut hosted = 0;
        let mut freestanding = 0;
        for key in nros_orchestration_ir::board_path_keys() {
            // The exact composition `build_main` performs.
            let links_std = nros_orchestration_ir::board_entry_links_std(key).unwrap_or(true);
            let rendered = hosted_std_scaffold_ts(links_std).to_string();
            let names_std = rendered.contains("std");
            assert_eq!(
                names_std,
                links_std,
                "`{key}`: links_std = {links_std}, but the emitted scaffold {} a `std` path",
                if names_std { "names" } else { "does not name" }
            );
            if links_std {
                hosted += 1;
            } else {
                freestanding += 1;
            }
        }
        // Both arms must be exercised, or the assertion above is one-sided.
        // One hosted key since phase-500 W1 dropped `native` (`linux` is the
        // host board's one name).
        assert!(hosted >= 1, "only {hosted} hosted board key(s)");
        assert!(
            freestanding >= 10,
            "only {freestanding} freestanding board key(s)"
        );
    }

    /// Issue 1759 — every board key gets a `main` on a target with an OS: the
    /// hosted `fn main()` when its entry links `std`, the C-ABI `main(argc,
    /// argv)` on EVERY OS target when it does not.
    ///
    /// The C-ABI arm used to be `#[cfg(target_os = "nuttx")]` for every board,
    /// which said "a C runtime calls `main` only on NuttX". `threadx-linux` is a
    /// `board-run` (`#![no_std]` + `#![no_main]`) entry built for
    /// `x86_64-unknown-linux-gnu`, so under that cfg it had no `main` at all.
    /// Asserted per KEY over the whole table, through the composition the entry
    /// point performs, so a board added later is covered without an edit here.
    #[test]
    fn a_no_std_board_gets_the_c_runtime_main_on_every_os_target() {
        let mut freestanding = 0;
        for key in nros_orchestration_ir::board_path_keys() {
            let links_std = nros_orchestration_ir::board_entry_links_std(key).unwrap_or(true);
            let cfg = c_runtime_main_cfg(links_std).to_string();
            if links_std {
                assert!(
                    cfg.contains("target_os = \"nuttx\"") && !cfg.contains("not"),
                    "`{key}`: hosted entry, but the C-runtime arm is `{cfg}`"
                );
            } else {
                freestanding += 1;
                assert!(
                    cfg.contains("not (target_os = \"none\")"),
                    "`{key}`: `#![no_std]` entry, but the C-runtime arm is `{cfg}` — \
                     a `board-run` image on an OS target other than the one named \
                     would have no `main`"
                );
            }
        }
        assert!(
            nros_orchestration_ir::board_entry_links_std("threadx-linux") == Some(false),
            "threadx-linux is the case this test exists for (issue 1759)"
        );
        assert!(
            freestanding >= 10,
            "only {freestanding} freestanding key(s)"
        );
    }

    /// An UNKNOWN board key keeps the pre-1381 behaviour: assume hosted.
    ///
    /// An out-of-tree board reaches this macro through `NROS_BOARD_FRAMEWORK`
    /// with no row in `BOARD_PATHS`, and dropping its `fn main()` would be an
    /// undefined-`main` link error minutes later instead of a compile error
    /// where the mismatch is.
    #[test]
    fn an_unknown_board_key_is_assumed_hosted() {
        assert_eq!(
            nros_orchestration_ir::board_entry_links_std("some-out-of-tree-board"),
            None
        );
        let links_std =
            nros_orchestration_ir::board_entry_links_std("some-out-of-tree-board").unwrap_or(true);
        assert!(
            hosted_std_scaffold_ts(links_std)
                .to_string()
                .contains("std")
        );
    }
}

#[cfg(test)]
mod contract_monitor_tests {
    use super::*;
    use nros_orchestration_ir::{
        ResolvedSchedTask,
        contract_monitors::{AgeRow, MonitorRow},
    };

    fn row(fqn: &str, topic: &str) -> MonitorRow {
        MonitorRow {
            topic: topic.into(),
            fqn: fqn.into(),
            min_rate_hz_milli: 5_000,
            min_rate_tolerance_us: None,
            min_rate_note: None,
            max_latency_ms: 0,
            route_trigger: String::new(),
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction: String::new(),
            reaction_id: 0,
            mechanism: 0,
        }
    }

    fn sched_task(name: &str, members: &[(&str, &str)]) -> ResolvedSchedTask {
        ResolvedSchedTask {
            name: name.into(),
            priority: 1,
            stack_bytes: None,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: members
                .iter()
                .map(|(n, g)| (n.to_string(), g.to_string()))
                .collect(),
        }
    }

    // phase-562 W10.
    /// RTIC runs each derived level as one software task: most urgent first, the
    /// least urgent boots at RTIC priority 1, and the hardware tasks sit above
    /// the top. A table the board cannot run is refused, naming the board.
    #[test]
    fn rtic_levels_are_priorities_one_per_level_and_refused_past_the_board() {
        let with_prio = |name: &str, prio: i64| ResolvedSchedTask {
            priority: prio,
            ..sched_task(name, &[(name, "g")])
        };
        let ns = BTreeMap::new();
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                with_prio("low", 2),
                with_prio("high", 9),
                with_prio("mid", 5),
            ],
        };
        let plan = rtic_level_plan(&table, &ns, 4, true, 3, "mps2-an385-rtic").expect("fits");
        let order: Vec<(u8, u8)> = plan.levels.iter().map(|l| (l.index, l.priority)).collect();
        assert_eq!(
            order,
            vec![(0, 3), (1, 2), (2, 1)],
            "most urgent first; boot at 1"
        );
        assert_eq!((plan.boot, plan.top), (2, 3));
        assert!(plan.levels[0].groups.to_string().contains("\"high\""));

        let refused = |r: syn::Result<RticLevelPlan>| match r {
            Ok(_) => panic!("must refuse"),
            Err(e) => e.to_string(),
        };
        let e = refused(rtic_level_plan(&table, &ns, 2, true, 3, "mps2-an385-rtic"));
        assert!(
            e.contains("2 dispatcher") && e.contains("mps2-an385-rtic"),
            "{e}"
        );
        let e = refused(rtic_level_plan(&table, &ns, 4, false, 3, "mps2-an385-rtic"));
        assert!(e.contains("level wake"), "{e}");
        let e = refused(rtic_level_plan(&table, &ns, 4, true, 1, "mps2-an385-rtic"));
        assert!(e.contains("NVIC priorities"), "{e}");
        let tied = ResolvedSchedTaskTable {
            sched_tasks: vec![with_prio("a", 4), with_prio("b", 4)],
        };
        let e = refused(rtic_level_plan(&tied, &ns, 4, true, 3, "mps2-an385-rtic"));
        assert!(e.contains("same priority"), "{e}");
    }

    /// Issue 1943 -- a sched task registers a node only when it admits one of the
    /// node's groups, so three sched tasks no longer install each component three
    /// times. GitHub #6664 -- a node the table names no group for registers on
    /// the boot task only (RFC-0150 S2.R5), guarded on the boot task's first
    /// member and reported; it used to be emitted bare, on every task.
    #[test]
    fn a_sched_task_registers_only_the_nodes_whose_groups_it_runs() {
        // The Rust road's shape: the name rides the launch identity only.
        let node = |name: &str| LoweredNode {
            identity: Some(nros_entry_lower::NodeIdentity::new(name, "/")),
            ..LoweredNode::bare(&format!("{name}_pkg"))
        };
        let nodes = [node("ctrl"), node("telem"), node("loose")];
        let calls: Vec<proc_macro2::TokenStream> = ["CTRL", "TELEM", "LOOSE"]
            .iter()
            .map(|c| {
                let id = Ident::new(c, Span::call_site());
                quote! { #id(); }
            })
            .collect();
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", &[("ctrl", "c")]),
                sched_task("low", &[("telem", "t"), ("telem", "t2")]),
            ],
        };
        let out: Vec<String> = sched_task_guarded_register_calls(&nodes, &calls, &table)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            out[0].contains("group_active (\"ctrl\" , \"/\" , \"c\")"),
            "{}",
            out[0]
        );
        assert!(out[0].contains("CTRL ()"), "{}", out[0]);
        assert!(
            out[1].contains("\"t\"") && out[1].contains("\"t2\""),
            "{}",
            out[1]
        );
        assert!(
            out[2].contains("group_active (\"ctrl\" , \"/\" , \"c\")"),
            "a groupless node runs on the boot task `high`, probed by its member: {}",
            out[2]
        );
        assert!(out[2].contains("LOOSE ()"), "{}", out[2]);
        assert!(
            out[2].contains("the default task `high` (no task binding)"),
            "the placement is reported: {}",
            out[2]
        );
        assert_ne!(out[2], "LOOSE () ;", "the bare, every-task call is gone");

        // A boot task with no members is the wildcard: the probe is a group no
        // node declares, which only the wildcard admits.
        let wild = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("boot", &[]),
                sched_task("high", &[("ctrl", "c")]),
            ],
        };
        let out = sched_task_guarded_register_calls(&nodes, &calls, &wild)[2].to_string();
        assert!(out.contains("nros-default-task"), "{out}");
        assert!(out.contains("the default task `boot`"), "{out}");
    }

    /// GitHub #6664 -- a node whose groups run on two sched tasks is refused,
    /// naming the node and each binding; one task per node passes (the
    /// negative control).
    #[test]
    fn a_node_split_across_sched_tasks_is_refused_by_name() {
        let split = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("chain1", &[("chain_source", "chain1")]),
                sched_task("chain2", &[("chain_source", "chain2")]),
            ],
        };
        let msg = split_node_refusal(&split).expect("a split node is refused");
        assert!(msg.contains("node `chain_source`"), "{msg}");
        assert!(msg.contains("`chain1` -> `chain1`"), "{msg}");
        assert!(msg.contains("`chain2` -> `chain2`"), "{msg}");

        let one_each = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("chain1", &[("chain1_head", "chain1")]),
                sched_task("chain2", &[("chain2_head", "chain2")]),
            ],
        };
        assert_eq!(split_node_refusal(&one_each), None);
        let two_groups_one_task = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", &[("ctrl", "a"), ("ctrl", "b")]),
                sched_task("low", &[("telem", "t")]),
            ],
        };
        assert_eq!(split_node_refusal(&two_groups_one_task), None);
    }

    /// Issue 1676 — an uncontracted image carries none of it: both streams
    /// empty, so its expansion is byte-identical to before.
    /// phase-462 W4c -- no mode deadlines, no switch budget.
    static NO_MODE_SCHED_TASKS: nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines =
        nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines {
            sched_tasks: Vec::new(),
            deadlines: Vec::new(),
            not_lowered: Vec::new(),
        };
    static NO_MODES: ModeTokens<'static> = ModeTokens {
        sched_task: &NO_MODE_SCHED_TASKS,
        switch: &[],
        single_sched_task: None,
    };

    #[test]
    fn an_uncontracted_entry_emits_nothing() {
        let (items, call) = contract_monitor_tokens(
            &(Vec::new(), Vec::<AgeRow>::new()),
            &[],
            None,
            &BTreeMap::new(),
            None,
            &NO_MODES,
        );
        assert!(items.is_empty() && call.is_empty());
    }

    /// phase-462 W3b -- a model with a hazard its table observes bakes the
    /// hazard table and installs it after the monitor tables, on the same
    /// executor.
    /// GitHub #7325 -- a contract's companion-carried topic, read from the
    /// model's own YAML, bakes a table the expansion parses and an install call;
    /// an image with no such topic bakes neither.
    #[test]
    fn a_companion_topic_bakes_its_table_and_install_call() {
        let yaml = "meta:\n  version: 1\nstructure:\n  nodes: {}\n  \
                    topics:\n    /planning/trajectory:\n      type: std_msgs/msg/Empty\n      \
                    sub: [/control/ctl/trajectory]\n\
                    contracts:\n  topics:\n    /planning/trajectory:\n      \
                    e2e: { data_id: 257, carrier: companion }\n";
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(yaml).expect("parses");
        let rows =
            nros_orchestration_ir::e2e_companion::companion_rows(&model, |_| true).expect("rows");
        let (items, call) = companion_tokens(&rows).expect("tokens");
        let items = items.to_string();
        assert!(items.contains("\"/planning/trajectory\""), "{items}");
        assert!(items.contains("0x0101"), "{items}");
        assert!(items.contains("ENABLED"), "{items}");
        assert!(
            call.to_string().contains("nros_install_companions"),
            "{call}"
        );
        let (none, none_call) = companion_tokens(&[]).expect("tokens");
        assert!(none.is_empty() && none_call.is_empty());
    }

    // GitHub #7749.
    /// A contract-declared miss tolerance reaches the expansion: the table is
    /// baked, the install call names it, and a sched-task entry installs each
    /// task's rows on the executor of that task's nodes; no weakly-hard
    /// callback bakes nothing.
    #[test]
    fn a_weakly_hard_callback_bakes_its_miss_window_and_install_call() {
        let yaml = "meta:\n  version: 1\nstructure:\n  nodes:\n    /wh:\n      scope: /\n    \
                    /hard:\n      scope: /\n  topics: {}\ncontracts:\n  node_paths:\n    \
                    /wh/on_step:\n      output: []\n      \
                    trigger: { kind: timer, value: { rate_hz: 20.0 } }\n      \
                    max_latency_ms: 10.0\n      miss: { tolerate_n: 1, tolerate_w: 4 }\n    \
                    /hard/tick:\n      output: []\n      \
                    trigger: { kind: timer, value: { rate_hz: 10.0 } }\n      \
                    max_latency_ms: 10.0\n";
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(yaml).expect("parses");
        let rows = nros_orchestration_ir::miss_window::miss_window_rows(&model, |_| true).rows;
        assert_eq!(rows.len(), 1, "{rows:?}");

        let (items, call) = miss_window_tokens(&rows, None, &BTreeMap::new()).expect("tokens");
        let items = items.to_string();
        assert!(items.contains("\"/wh/on_step\""), "{items}");
        assert!(items.contains("TimerPeriodUs (50000)"), "{items}");
        assert!(items.contains("in_window : Some ((1 , 4))"), "{items}");
        let call = call.to_string();
        assert!(
            call.contains("install_contract_miss_windows (__nros_exec , & __nros_miss_windows_0 :: NROS_MISS_WINDOWS ,)"),
            "{call}"
        );

        // Two sched tasks: only the one holding `/wh` gets a table, and its
        // install is selected by that task's member.
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("a", &[("hard", "g")]),
                sched_task("b", &[("wh", "g")]),
            ],
        };
        let (items, call) =
            miss_window_tokens(&rows, Some(&table), &BTreeMap::new()).expect("tokens");
        assert!(items.to_string().contains("__nros_miss_windows_0"));
        assert!(!items.to_string().contains("__nros_miss_windows_1"));
        assert!(
            call.to_string()
                .contains("group_active (\"wh\" , \"/\" , \"g\")"),
            "{call}"
        );

        let (none, none_call) = miss_window_tokens(&[], None, &BTreeMap::new()).expect("tokens");
        assert!(none.is_empty() && none_call.is_empty());
    }

    #[test]
    fn a_hazard_the_table_observes_is_baked_and_installed() {
        let yaml = "meta:\n  version: 1\nstructure:\n  scopes:\n    d.launch.xml:\n      \
                    file: d.launch.xml\n  nodes:\n    /h:\n      scope: d.launch.xml\n      \
                    pkg: d\n      exec: h\n      node_name: h\n      namespace: /\n  \
                    topics:\n    /scan:\n      type: std_msgs/msg/Empty\n      sub: [/h/scan]\n\
                    contracts:\n  sub_endpoints:\n    /h/scan:\n      max_outage_ms: 100.0\n      \
                    on_violation:\n        on: [omission]\n        reaction: /h/react\n  \
                    hazards:\n    d.launch.xml/lost:\n      monitors:\n        - members: [/scan]\n";
        // The guard's subscriber reacts: only then is its age row a detector
        // (rlm register K16, #6636).
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(yaml).expect("parses");
        let ages = nros_orchestration_ir::contract_monitors::age_rows(&model).expect("ages");
        let rows = (Vec::new(), ages);
        let (items, call) =
            contract_monitor_tokens(&rows, &[], None, &BTreeMap::new(), Some(&model), &NO_MODES);
        let items = items.to_string();
        let call = call.to_string();
        assert!(items.contains("NROS_HAZARDS"), "{items}");
        assert!(items.contains("\"d.launch.xml/lost\""), "{items}");
        let mons = call.find("install_contract_monitors").expect("monitors");
        let hz = call.find("install_contract_hazards").expect("hazards");
        assert!(hz > mons, "{call}");
        // Without the model the same rows bake no hazard and no install.
        let (_, plain) =
            contract_monitor_tokens(&rows, &[], None, &BTreeMap::new(), None, &NO_MODES);
        assert!(!plain.to_string().contains("install_contract_hazards"));
    }

    /// phase-462 W4c -- the executor's sched task's deadline rows ride its mode
    /// tables at the DEFAULT sched context, the base's value in table 0, with
    /// each mode's switch budget; another executor's sched task bakes none.
    #[test]
    fn a_mode_that_moves_a_sched_task_deadline_bakes_it_on_that_executor() {
        let base = vec![row("/talker/chatter", "/chatter")];
        let rows = (base.clone(), Vec::<AgeRow>::new());
        let modes = vec![("tight".to_string(), base, Vec::<AgeRow>::new())];
        let sched_task = nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines {
            sched_tasks: vec!["derived-talker".to_string()],
            deadlines: vec![vec![5_000], vec![2_000]],
            not_lowered: Vec::new(),
        };
        let switch = [(50, "//enter_tight".to_string())];
        let extra = |single: Option<&'static str>| ModeTokens {
            sched_task: &sched_task,
            switch: &switch,
            single_sched_task: single,
        };
        let (items, _) = contract_monitor_tokens(
            &rows,
            &modes,
            None,
            &BTreeMap::new(),
            None,
            &extra(Some("derived-talker")),
        );
        let items = items.to_string();
        assert!(
            items.contains("sc : 0u8 , deadline_us : 5000u32"),
            "{items}"
        );
        assert!(
            items.contains("sc : 0u8 , deadline_us : 2000u32"),
            "{items}"
        );
        assert!(items.contains("switch_budget_ms : 50u32"), "{items}");
        let (other, _) = contract_monitor_tokens(
            &rows,
            &modes,
            None,
            &BTreeMap::new(),
            None,
            &extra(Some("x")),
        );
        assert!(
            !other.to_string().contains("deadline_us"),
            "not this sched task"
        );
    }

    /// phase-462 W4 -- a model with a mode bakes one variant per mode beside
    /// the base table (the base's cells, the mode's numbers), installs them
    /// after the base, and names the mode's id as a constant.
    #[test]
    fn a_contract_mode_bakes_a_variant_table_and_an_id() {
        let base = vec![row("/talker/chatter", "/chatter")];
        let mut relaxed = base.clone();
        relaxed[0].min_rate_hz_milli = 1_000;
        let rows = (base, Vec::<AgeRow>::new());
        let modes = vec![("degraded-safe".to_string(), relaxed, Vec::<AgeRow>::new())];
        let (items, call) =
            contract_monitor_tokens(&rows, &modes, None, &BTreeMap::new(), None, &NO_MODES);
        let items = items.to_string();
        let call = call.to_string();
        assert!(items.contains("NROS_MODE_MONITORS_1"), "{items}");
        assert!(items.contains("NROS_MODE_TABLES"), "{items}");
        assert!(items.contains("min_rate_hz_milli : 1000u32"), "{items}");
        assert!(items.contains("NROS_MODE_DEGRADED_SAFE"), "{items}");
        let mons = call.find("install_contract_monitors").expect("monitors");
        let md = call.find("install_contract_modes").expect("modes");
        assert!(md > mons, "{call}");
        // No modes: byte-identical to before -- no variant, no install.
        let (plain_items, plain) =
            contract_monitor_tokens(&rows, &[], None, &BTreeMap::new(), None, &NO_MODES);
        assert!(!plain_items.to_string().contains("NROS_MODE"));
        assert!(!plain.to_string().contains("install_contract_modes"));
    }

    /// Issue 1676 — a contracted single-executor entry bakes ONE table, rooted
    /// at `::nros`, and installs it through `install_contract_monitors` on the
    /// runtime's executor, mapping a refusal to a named capability error.
    #[test]
    fn a_contracted_entry_bakes_and_installs_its_table() {
        let rows = (
            vec![row("/talker/chatter", "/chatter")],
            Vec::<AgeRow>::new(),
        );
        let (items, call) =
            contract_monitor_tokens(&rows, &[], None, &BTreeMap::new(), None, &NO_MODES);
        let items = items.to_string();
        let call = call.to_string();
        assert!(items.contains("mod __nros_contract_monitors_0"), "{items}");
        assert!(items.contains(":: nros :: monitor"), "{items}");
        assert!(
            !items.contains("nros_node"),
            "the expansion reaches only `nros`: {items}"
        );
        assert!(items.contains("NROS_CONTRACT_REPORTER"), "{items}");
        assert!(call.contains("install_contract_monitors"), "{call}");
        assert!(call.contains("executor_handle"), "{call}");
        assert!(call.contains("\"contract_monitors\""), "{call}");
        assert!(
            !call.contains("group_active"),
            "single executor: no selection: {call}"
        );
    }

    /// Issue 1676 — a sched-task entry slices the rows per sched task (the C/C++ packs'
    /// rule) and picks its table at run time by a member only that sched task's
    /// executor admits; a sched task whose nodes carry no contract gets no table.
    #[test]
    fn a_sched_task_entry_installs_each_sched_tasks_own_rows() {
        let rows = (
            vec![
                row("/ctrl/cmd", "/cmd"),
                row("/telem/telemetry", "/telemetry"),
            ],
            Vec::<AgeRow>::new(),
        );
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("fast", &[("ctrl", "g")]),
                sched_task("slow", &[("telem", "g")]),
                sched_task("idle", &[("logger", "g")]),
            ],
        };
        let ns: BTreeMap<String, String> = ["ctrl", "telem", "logger"]
            .iter()
            .map(|n| (n.to_string(), "/".to_string()))
            .collect();
        let (items, call) = contract_monitor_tokens(&rows, &[], Some(&table), &ns, None, &NO_MODES);
        let items = items.to_string();
        let call = call.to_string();
        assert!(items.contains("__nros_contract_monitors_0"), "{items}");
        assert!(items.contains("__nros_contract_monitors_1"), "{items}");
        assert!(!items.contains("__nros_contract_monitors_2"), "{items}");
        let t0 = items.find("__nros_contract_monitors_0").unwrap();
        let t1 = items.find("__nros_contract_monitors_1").unwrap();
        assert!(items[t0..t1].contains("/cmd") && !items[t0..t1].contains("/telemetry"));
        assert!(items[t1..].contains("/telemetry") && !items[t1..].contains("\"/cmd\""));
        assert!(
            call.contains("group_active (\"ctrl\" , \"/\" , \"g\")"),
            "{call}"
        );
        assert!(
            call.contains("group_active (\"telem\" , \"/\" , \"g\")"),
            "{call}"
        );
        assert!(!call.contains("logger"), "{call}");
    }
}

#[cfg(test)]
mod leaf_axis_tests {
    //! A Form-1 `nros::main!()` wires the capability axes its leaf declares in
    //! `[system] features`, and refuses one it cannot honour. Each case
    //! expands the macro over a throwaway leaf (`Cargo.toml` + `system.toml`),
    //! so what is asserted is the emitted entry itself.
    use super::*;

    struct Leaf(PathBuf);
    impl Drop for Leaf {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Expand `nros::main!(<args>)` in a leaf whose `system.toml` carries
    /// `extra` in `[system]`, with one image on `board`.
    fn expand(args: &str, board: &str, extra: &str) -> Result<String, String> {
        expand_in(args, board, extra, "")
    }

    /// [`expand`] with `deps` appended to the leaf's `Cargo.toml`.
    fn expand_in(args: &str, board: &str, extra: &str, deps: &str) -> Result<String, String> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "nros-macros-leaf-axes-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let leaf = Leaf(dir.clone());
        std::fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"axis_leaf\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{deps}"
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("system.toml"),
            format!(
                "[system]\nname = \"axis_leaf\"\nrmw = \"zenoh\"\n{extra}\n\n\
                 [image.a]\nboard = \"{board}\"\n"
            ),
        )
        .unwrap();
        let args: MainArgs = syn::parse_str(args).map_err(|e| e.to_string())?;
        // Held because `build_main` also reads `NROS_BOARD_FRAMEWORK`, which
        // `an_unknown_framework_is_an_error_not_owned_spin` sets.
        let _env = TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        ENTRY_ENV_OVERRIDE.with(|m| {
            let mut m = m.borrow_mut();
            m.insert(
                "CARGO_MANIFEST_DIR".into(),
                leaf.0.to_string_lossy().into_owned(),
            );
            m.insert("CARGO_PKG_NAME".into(), "axis_leaf".into());
        });
        let out = build_main(args)
            .map(|t| t.to_string())
            .map_err(|e| e.to_string());
        ENTRY_ENV_OVERRIDE.with(|m| m.borrow_mut().clear());
        out
    }

    /// phase-484 W4g — an out-of-tree board reaches Form 1 through the board
    /// crate's own `type`, handed over as `NROS_BOARD_TYPE`; without it the
    /// unknown key is still refused, naming the route.
    #[test]
    fn form1_takes_an_out_of_tree_board_type_from_the_build_script() {
        ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut()
                .insert("NROS_BOARD_TYPE".into(), "::my_board::MyBoard".into());
        });
        let out = expand("", "my-board", "").unwrap();
        assert!(out.contains("my_board :: MyBoard"), "type not used:\n{out}");

        let err = expand("", "my-board", "").unwrap_err();
        assert!(err.contains("unknown board `my-board`"), "{err}");
        // Issue 2849 -- the descriptor's route comes first.
        let descriptor = err
            .find("[board.entry] type")
            .expect("names the descriptor route");
        assert!(err.contains("nros-board.toml"), "{err}");
        let crate_meta = err
            .find("[package.metadata.nros.board] type")
            .expect("{err}");
        assert!(descriptor < crate_meta, "{err}");
    }

    /// RFC-0111 D2/D3 (phase-562 W3) — one board, two entries, chosen by the
    /// image's `framework` against the SHIPPED mps2 descriptor (the file
    /// `nros build` names as `NROS_BOARD_TOML`): no `framework` is the
    /// direct-exec `Mps2An385` entry, `framework = "rtic"` the `#[rtic::app]`
    /// over `RticMps2An385` (its descriptor `entry_types` row).
    #[test]
    fn one_mps2_board_expands_direct_exec_or_rtic_by_the_image_framework() {
        let with_descriptor = |board: &str| expand_with_mps2_descriptor("", board, "");
        let direct = with_descriptor("mps2-an385-baremetal").unwrap();
        assert!(direct.contains("Mps2An385"), "{direct}");
        assert!(!direct.contains("RticMps2An385"), "{direct}");
        assert!(!direct.contains("rtic :: app"), "{direct}");

        // The RTIC entry registers no stock node interfaces, so the leaf
        // opts out, as every shipped RTIC image does.
        let rtic = expand_with_mps2_descriptor("", MPS2_RTIC, RTIC_OPT_OUT).unwrap();
        assert!(rtic.contains("rtic :: app"), "{rtic}");
        assert!(rtic.contains("RticMps2An385"), "{rtic}");

        // Without the descriptor the board's list is unread, and the refusal
        // says so rather than only "it boots owned-spin".
        let err = expand("", MPS2_RTIC, RTIC_OPT_OUT).unwrap_err();
        assert!(err.contains("NROS_BOARD_TOML"), "{err}");
    }

    /// The `[image.a] board = "<this>"` line [`expand`] writes, spelled so
    /// the image also states `framework = "rtic"`: the MPS2-AN385 bare-metal
    /// board with the RTIC entry.
    const MPS2_RTIC: &str = "mps2-an385-baremetal\"\nframework = \"rtic";
    const RTIC_OPT_OUT: &str = "node_interfaces = \"none\"";

    /// [`expand`] with the MPS2-AN385 board descriptor named, as the cargo
    /// road names it for every image, so the board's `frameworks` list is
    /// read.
    fn expand_with_mps2_descriptor(args: &str, board: &str, extra: &str) -> Result<String, String> {
        let descriptor = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../boards/nros-board-mps2-an385/nros-board.toml");
        ENTRY_ENV_OVERRIDE.with(|m| {
            m.borrow_mut().insert(
                nros_orchestration_ir::BOARD_DESCRIPTOR_ENV.into(),
                descriptor.to_string_lossy().into_owned(),
            );
        });
        expand(args, board, extra)
    }

    /// Issue 2063 — `qemu-mps2-an385` named the emulator; an image that still
    /// authors it is refused naming the board's one name, never mapped.
    #[test]
    fn the_emulator_named_mps2_key_is_refused_naming_the_board() {
        let err = expand("", "qemu-mps2-an385", "").unwrap_err();
        assert!(err.contains("write `mps2-an385-baremetal`"), "{err}");
        assert!(expand("", "mps2-an385-baremetal", "").is_ok());
    }

    /// Issue 2101 — `threadx-qemu-riscv64` named the emulator; an image that
    /// still authors it is refused naming the board's one name, never mapped.
    #[test]
    fn the_emulator_named_threadx_riscv_key_is_refused_naming_the_board() {
        let err = expand("", "threadx-qemu-riscv64", "").unwrap_err();
        assert!(err.contains("write `rv-virt-threadx`"), "{err}");
        assert!(expand("", "rv-virt-threadx", "").is_ok());
    }

    /// Negative control: a leaf that names its board crate directly (every
    /// unmigrated leaf, and every generated workspace entry, which also names
    /// a facade) keeps the direct path, even beside a selection dependency.
    #[test]
    fn a_leaf_naming_its_board_crate_keeps_the_direct_path() {
        let deps = "\n[dependencies]\nnros-board-mps2-an385 = \"*\"\n\
                    axis_leaf_nros_selection = { path = \"x\" }\n";
        let out = expand_in("panic = \"own\"", "mps2-an385-baremetal", "", deps).unwrap();
        assert!(
            out.contains(":: nros_board_mps2_an385 :: Mps2An385"),
            "{out}"
        );
        assert!(!out.contains("axis_leaf_nros_selection"), "{out}");
        let out = expand_in("panic = \"own\"", "mps2-an385-baremetal", "", "").unwrap();
        assert!(!out.contains("axis_leaf_nros_selection"), "{out}");
    }

    /// RFC-0065 D5 amendment — `before_boot` is the FIRST statement of the
    /// boot on every shell that has one, typed against the documented
    /// signature, and its error is the variant that names it.
    #[test]
    fn before_boot_runs_first_on_the_owned_spin_and_zephyr_shells() {
        for (board, first_after) in [("linux", "setup_transport"), ("zephyr", "wait_network")] {
            let out = expand("before_boot = my_pkg::open_can", board, "").unwrap();
            let hook = out
                .find("my_pkg :: open_can")
                .unwrap_or_else(|| panic!("{board}: hook not emitted:\n{out}"));
            let next = out[hook..]
                .find(first_after)
                .unwrap_or_else(|| panic!("{board}: `{first_after}` not after the hook"));
            assert!(next > 0, "{board}");
            assert!(
                out.contains("fn () -> :: core :: result :: Result < () , & 'static str >"),
                "{board}: hook not typed against the documented signature:\n{out}"
            );
            assert!(out.contains("RuntimeError :: BeforeBoot"), "{board}");
        }
        // Absent ⇒ nothing emitted.
        let out = expand("", "linux", "").unwrap();
        assert!(!out.contains("__nros_before_boot"), "{out}");
    }

    /// phase-535 W6 — a launch-addressed RTIC entry registers the launch's
    /// nodes (with their launch facts) and not the leaf's package list; a
    /// leaf keeps its list.
    #[test]
    fn a_launch_addressed_rtic_entry_registers_the_launch_node_set() {
        let launch = render_register_calls(&[LoweredNode::bare("talker_pkg")]);
        let leaf = vec![quote! { ::leaf_pkg::register(&mut __nros_rt).expect("x"); }];
        let ws = rtic_register_tokens(true, &launch, &leaf).to_string();
        assert!(ws.contains("talker_pkg :: register (runtime)"), "{ws}");
        assert!(ws.contains("runtime . node_identity"), "{ws}");
        assert!(!ws.contains("leaf_pkg"), "{ws}");
        let own = rtic_register_tokens(false, &launch, &leaf).to_string();
        assert!(own.contains("leaf_pkg :: register"), "{own}");
        assert!(!own.contains("talker_pkg"), "{own}");
    }

    /// RTIC's `#[init]` owns the first statement, so the key is refused there,
    /// naming the framework, rather than silently dropped.
    #[test]
    fn before_boot_is_refused_on_a_framework_that_owns_init() {
        let err = expand_with_mps2_descriptor("before_boot = my_pkg::open_can", MPS2_RTIC, "")
            .unwrap_err();
        assert!(err.contains("before_boot") && err.contains("RTIC"), "{err}");
    }

    /// A string is the commonest slip (every other key takes one), so it gets
    /// a message showing the path form.
    #[test]
    fn before_boot_takes_a_path_not_a_string() {
        let err = match syn::parse_str::<MainArgs>("before_boot = \"my_pkg::open_can\"") {
            Ok(_) => panic!("a string must be refused"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("function PATH"), "{err}");
        let ok = syn::parse_str::<MainArgs>("before_boot = my_pkg::open_can").unwrap();
        assert!(ok.before_boot.is_some());
    }

    /// The case issue 1766 measured: `param_services` declared, nothing
    /// registered.
    #[test]
    fn form1_wires_a_declared_param_services_axis() {
        let out = expand("", "linux", "features = [\"param_services\"]").unwrap();
        assert!(
            out.contains("apply_param_services"),
            "no services wired:\n{out}"
        );
        assert!(
            out.contains("PARAM_SERVICES_ENABLED"),
            "no feature assert:\n{out}"
        );
        // Issue 2777 -- and the store the services write into is carved.
        assert!(
            out.contains("PARAM_STORE_CARVED_SLOTS") && out.contains("PARAM_STORE_NOT_CARVED"),
            "no carve assert:\n{out}"
        );
        // ... and it names the command for this leaf's image.
        assert!(
            out.contains("nros-cargo.toml") || out.contains("nros build"),
            "no road hint:\n{out}"
        );
        let none = expand("", "linux", "node_interfaces = \"none\"").unwrap();
        assert!(!none.contains("PARAM_STORE_CARVED_SLOTS"), "{none}");
    }

    /// phase-461 W6 -- `params` builds the store and registers nothing; with
    /// `param_services` beside it the services win and the store is theirs.
    #[test]
    fn form1_wires_a_declared_params_axis_as_the_store_alone() {
        // The stock default would add `param_services`; this image opts out.
        let out = expand(
            "",
            "linux",
            "features = [\"params\"]\nnode_interfaces = \"none\"",
        )
        .unwrap();
        assert!(out.contains("apply_param_store"), "no store wired:\n{out}");
        assert!(
            out.contains("PARAM_STORE_ENABLED"),
            "no feature assert:\n{out}"
        );
        assert!(!out.contains("apply_param_services"), "{out}");

        let both = expand("", "linux", "features = [\"param_services\", \"params\"]").unwrap();
        assert!(both.contains("apply_param_services"), "{both}");
        assert!(!both.contains("apply_param_store"), "{both}");
    }

    #[test]
    fn form1_wires_lifecycle_with_its_autostart_and_asserts_every_axis_feature() {
        let out = expand(
            "",
            "linux",
            "features = [\"lifecycle\", \"rosout\", \"safety\"]\n\n[lifecycle]\nautostart = \"active\"",
        )
        .unwrap();
        // RFC-0128 D2 -- a self-bringup's one node is the managed one.
        assert!(
            out.contains("apply_lifecycle_self_bringup (2u8)"),
            "lifecycle not wired:\n{out}"
        );
        for flag in [
            "LIFECYCLE_SERVICES_ENABLED",
            "ROSOUT_ENABLED",
            "SAFETY_E2E_ENABLED",
        ] {
            assert!(out.contains(flag), "no `{flag}` assert:\n{out}");
        }
        // phase-556 W13 -- the stock parameter services come with the default.
        assert!(out.contains("apply_param_services"), "{out}");
    }

    /// phase-556 W13 -- a leaf declaring nothing gets the stock node
    /// interfaces: the six parameter services wired, and both features
    /// asserted.
    #[test]
    fn a_leaf_with_no_features_gets_the_stock_node_interfaces() {
        let out = expand("", "linux", "").unwrap();
        for present in [
            "apply_param_services",
            "PARAM_SERVICES_ENABLED",
            "ROSOUT_ENABLED",
        ] {
            assert!(out.contains(present), "`{present}` not emitted:\n{out}");
        }
    }

    /// Negative control: a leaf that opts out with `node_interfaces = "none"`
    /// and declares nothing emits none of it, so the assertions above are
    /// about the declaration and the default.
    #[test]
    fn a_leaf_that_opts_out_of_the_node_interfaces_wires_nothing() {
        let out = expand("", "linux", "node_interfaces = \"none\"").unwrap();
        for absent in [
            "apply_param_services",
            "apply_lifecycle",
            "PARAM_SERVICES_ENABLED",
            "LIFECYCLE_SERVICES_ENABLED",
            "ROSOUT_ENABLED",
        ] {
            assert!(!out.contains(absent), "`{absent}` emitted:\n{out}");
        }
    }

    #[test]
    fn an_axis_that_cannot_be_honoured_is_refused_by_name() {
        let e = expand("", "linux", "features = [\"param_servics\"]").unwrap_err();
        assert!(
            e.contains("param_servics") && e.contains("known axes"),
            "{e}"
        );
        // RTIC registers no runtime services: refused, not dropped.
        let e = expand_with_mps2_descriptor("", MPS2_RTIC, "features = [\"param_services\"]")
            .unwrap_err();
        assert!(e.contains("RTIC") && e.contains("param_services"), "{e}");
    }

    /// `nros::main!` registers a `dispatch = "deferred"` component inline: the
    /// board's loop is the only task, so a deferral there would queue
    /// callbacks nothing drains (`nros check` owns the dispatch lint, issue
    /// 1278).
    #[test]
    fn main_does_not_defer_a_deferred_component() {
        let row = "[[component]]\npkg = \"axis_leaf\"\nname = \"n\"\ndispatch = \"deferred\"\n";
        let out = expand("", "linux", row).unwrap();
        assert!(out.contains("axis_leaf :: register"), "{out}");
        assert!(!out.contains("defer"), "{out}");
    }
}

#[cfg(test)]
mod launch_axis_tests {
    //! The LAUNCH arm (`nros::main!(launch = …)`) wires lifecycle from a node's
    //! `lifecycle_autostart`, and until now asserted no feature for it: an
    //! entry without `nros/lifecycle-services` built, booted and registered no
    //! lifecycle services. These cases read a SystemModel the way the launch
    //! arm does and check the tokens it emits.
    use super::*;
    use nros_orchestration_ir::overlay::LoadedModel;
    use ros_launch_manifest_model::{Autostart, NodeInstance, SystemModel};

    fn model(autostart: Option<Autostart>, features: &[&str]) -> LoadedModel {
        model_of(&[("/talker", autostart.is_some(), autostart)], features)
    }

    /// Nodes `(fqn, managed, autostart)` in declaration order.
    fn model_of(nodes: &[(&str, bool, Option<Autostart>)], features: &[&str]) -> LoadedModel {
        let mut m = SystemModel::default();
        for (fqn, lifecycle, autostart) in nodes {
            m.structure.nodes.insert(
                (*fqn).into(),
                NodeInstance {
                    lifecycle: *lifecycle,
                    lifecycle_autostart: *autostart,
                    ..NodeInstance::default()
                },
            );
        }
        // phase-486 W3 -- the switches live in the overlay, not the model.
        let mut loaded = LoadedModel::bare(m);
        loaded.overlay.features = features.iter().map(|f| f.to_string()).collect();
        loaded
    }

    /// The emitted capability tokens of a launch-arm entry over `m`: the
    /// axis asserts, the lifecycle assert, and each managed node's call as its
    /// register call carries it.
    fn emitted(m: &LoadedModel) -> String {
        let caps = model_capabilities(m).expect("capabilities");
        let lifecycle = lifecycle_call_tokens(caps.has_managed_nodes, None);
        let axes = model_axis_assert_tokens(&caps);
        let per_node = m.managed_nodes().into_iter().map(|n| {
            let node = LoweredNode {
                identity: Some(NodeIdentity::new(&n.name, &n.namespace)),
                ..LoweredNode::default()
            };
            lifecycle_node_call_tokens(&node, n.autostart_code())
        });
        quote! { #axes #lifecycle #( #per_node )* }.to_string()
    }

    /// The case this follow-up closes: a managed node is wired AND asserted,
    /// so a build without the feature is a named compile error instead of a
    /// silent drop.
    #[test]
    fn a_lifecycle_node_is_asserted_on_the_launch_arm() {
        let out = emitted(&model(Some(Autostart::Active), &[]));
        assert!(
            out.contains("apply_lifecycle_node (\"/\" , \"talker\" , 2u8)"),
            "not wired:\n{out}"
        );
        assert!(
            out.contains("LIFECYCLE_SERVICES_ENABLED"),
            "no feature assert:\n{out}"
        );
        assert!(
            out.contains("lifecycle-services"),
            "message names no feature:\n{out}"
        );
        // Asserted once, not once per arm that reaches it.
        assert_eq!(
            out.matches("LIFECYCLE_SERVICES_ENABLED").count(),
            1,
            "{out}"
        );
    }

    /// RFC-0128 D2 -- of two nodes only the managed one gets a machine, under
    /// its own name; nothing registers on the executor's identity.
    #[test]
    fn only_the_managed_node_is_wired() {
        let out = emitted(&model_of(
            &[("/listener", false, None), ("/demo/talker", true, None)],
            &[],
        ));
        assert_eq!(out.matches("apply_lifecycle_node").count(), 1, "{out}");
        assert!(
            out.contains("apply_lifecycle_node (\"/demo\" , \"talker\" , 0u8)"),
            "{out}"
        );
        assert!(
            out.contains("lifecycle /demo/talker"),
            "failure names no node:\n{out}"
        );
        assert!(!out.contains("listener"), "{out}");
        assert!(!out.contains("apply_lifecycle_self_bringup"), "{out}");
    }

    /// RFC-0128 D6 -- two managed nodes keep their own autostart, and their
    /// disagreeing is not an error any more.
    #[test]
    fn two_managed_nodes_keep_their_own_autostart() {
        let out = emitted(&model_of(
            &[
                ("/a", true, Some(Autostart::Active)),
                ("/b", true, Some(Autostart::None)),
            ],
            &[],
        ));
        assert!(out.contains("\"a\" , 2u8"), "{out}");
        assert!(out.contains("\"b\" , 0u8"), "{out}");
    }

    /// An autostart on a node the model does not mark managed wires nothing.
    #[test]
    fn an_autostart_without_a_managed_node_wires_nothing() {
        let mut m = model_of(&[("/talker", false, Some(Autostart::Active))], &[]);
        m.overlay.node_interfaces =
            Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::None);
        let out = emitted(&m);
        assert!(out.trim().is_empty(), "emitted:\n{out}");
    }

    /// The sweep: every other axis the model's `execution.features` declares
    /// is asserted, including `lifecycle` with no node to wire it.
    #[test]
    fn every_declared_model_axis_is_asserted() {
        let out = emitted(&model(None, &["rosout", "safety", "lifecycle"]));
        for flag in [
            "ROSOUT_ENABLED",
            "SAFETY_E2E_ENABLED",
            "LIFECYCLE_SERVICES_ENABLED",
        ] {
            assert!(out.contains(flag), "no `{flag}` assert:\n{out}");
        }
        assert!(!out.contains("apply_lifecycle"), "nothing to wire:\n{out}");
        // `param_services` is asserted by `param_services_call`, not here.
        let out = emitted(&model(None, &["param_services"]));
        assert!(!out.contains("PARAM_SERVICES_ENABLED"), "{out}");
        assert!(
            model_capabilities(&model(None, &["param_services"]))
                .expect("capabilities")
                .param_services
        );
    }

    /// Issue 2700 -- the launch arm answers for the image the model was read
    /// for: an image-level opt-out drops the stock services the system
    /// declared, an image-level opt-in adds an axis, and the system list stays
    /// what an image-less read sees.
    #[test]
    fn the_capabilities_are_the_images_own() {
        use nros_orchestration_ir::node_interfaces::NodeInterfaces;
        let mut m = model(None, &["param_services", "rosout"]);
        m.overlay
            .image_node_interfaces
            .insert("small".into(), NodeInterfaces::None);
        m.overlay
            .images
            .insert("safe".into(), vec!["safety".to_string()]);
        let caps = |id: Option<&str>| model_capabilities(&m.clone().for_image(id)).unwrap();
        assert!(caps(None).param_services);
        let small = caps(Some("small"));
        assert!(!small.param_services, "the opt-out reaches the expansion");
        assert!(small.axes.iter().all(|a| a.declared != "rosout"));
        let safe = caps(Some("safe"));
        assert!(safe.param_services);
        assert!(safe.axes.iter().any(|a| a.declared == "safety"));
        assert!(caps(None).axes.iter().all(|a| a.declared != "safety"));
    }

    /// Issue 2772 -- the frameworks this macro refuses the node services on
    /// are exactly the ones whose image gets none by default, so the default
    /// never lands on a refusal.
    #[test]
    fn the_refused_frameworks_are_the_ones_defaulting_to_no_node_services() {
        for name in nros_orchestration_ir::FRAMEWORKS {
            let Some(shape) = framework_from_name(name) else {
                continue;
            };
            assert_eq!(
                shape == Framework::Rtic,
                nros_orchestration_ir::framework_without_node_services(name).is_some(),
                "{name}"
            );
        }
    }

    /// phase-556 W13 -- a model declaring nothing gets the stock node
    /// interfaces: `/rosout` asserted here, the parameter services by
    /// `param_services_call`.
    #[test]
    fn a_model_with_no_capabilities_gets_the_stock_node_interfaces() {
        let m = model(None, &[]);
        let out = emitted(&m);
        assert!(out.contains("ROSOUT_ENABLED"), "emitted:\n{out}");
        assert!(model_capabilities(&m).expect("capabilities").param_services);
    }

    /// Negative control: a model that opts out with `node_interfaces = "none"`
    /// and declares nothing emits none of it, so the assertions above are
    /// about the declaration and the default.
    #[test]
    fn a_model_that_opts_out_of_the_node_interfaces_emits_nothing() {
        let mut m = model(None, &[]);
        m.overlay.node_interfaces =
            Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::None);
        let out = emitted(&m);
        assert!(out.trim().is_empty(), "emitted:\n{out}");
        assert!(!model_capabilities(&m).expect("capabilities").param_services);
    }
}

/// Issue 2587 (phase-580 W3) — every fragment a tracked `system.toml`
/// includes is tracked too: the file is read expanded, so an edit to a
/// fragment must re-expand the macro, or the image keeps the old value while
/// reading as fresh.
fn track_system_toml_fragments(tracked: &mut Vec<PathBuf>) {
    let fragments: Vec<PathBuf> = tracked
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "system.toml"))
        .filter(|p| nros_system_include::has_include(p))
        .filter_map(|p| nros_system_include::read(p).ok())
        .flat_map(|e| e.files.into_iter().skip(1))
        .collect();
    tracked.extend(fragments);
}

#[cfg(test)]
mod system_toml_fragment_tests {
    use super::*;

    #[test]
    fn a_tracked_system_toml_tracks_its_fragments() {
        let td = std::env::temp_dir().join(format!("nros-macros-2587-{}", std::process::id()));
        let b = td.join("b");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(td.join("shared.toml"), "[[domain]]\nid = 1\n").unwrap();
        std::fs::write(b.join("system.toml"), "include = [\"../shared.toml\"]\n").unwrap();
        let mut tracked = vec![b.join("system.toml"), b.join("package.xml")];
        track_system_toml_fragments(&mut tracked);
        let _ = std::fs::remove_dir_all(&td);
        assert_eq!(tracked.len(), 3, "{tracked:?}");
        assert!(tracked[2].ends_with("shared.toml"), "{tracked:?}");
    }
}

#[cfg(test)]
mod contract_deadline_policy_tests {
    //! The Rust entry road carries the contract's `miss.action` into the sched
    //! task table it bakes, as the CLI's entry plan does for C/C++.
    use super::*;

    /// One contracted node path on sched task `rt`; `miss` is the path's miss
    /// policy (empty for none).
    fn model(miss: &str) -> ros_launch_manifest_model::SystemModel {
        let yaml = format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    demo.launch.xml:\n      \
             file: demo.launch.xml\n  nodes:\n    /control_node:\n      \
             scope: demo.launch.xml\n      pkg: demo\n      exec: control_node\n      \
             node_name: control_node\n      namespace: /\ncontracts:\n  node_paths:\n    \
             /control_node/on_ctrl:\n      output: []\n{miss}execution:\n  bindings:\n    \
             /control_node: rt\n  tasks:\n    rt:\n      class: real_time\n      \
             freertos:\n        priority: 3\n        deadline: 6ms\n"
        );
        ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml).expect("fixture parses")
    }

    #[test]
    fn a_contracts_miss_action_reaches_the_rust_entry_table() {
        let table = authored_sched_tasks(
            &model("      miss:\n        action: continue\n"),
            "freertos",
        )
        .expect("no disagreement");
        assert_eq!(table["rt"].deadline_policy.as_deref(), Some("warn"));
        assert_eq!(
            table["rt"].deadline_us,
            Some(6000),
            "the scoped deadline rides along"
        );
    }

    /// Negative control: the same model with no `miss` bakes no policy, so
    /// the assertion above is about the contract and nothing else.
    #[test]
    fn a_path_without_a_miss_policy_bakes_none() {
        let table = authored_sched_tasks(&model(""), "freertos").expect("no disagreement");
        assert_eq!(table["rt"].deadline_policy, None);
    }
}
