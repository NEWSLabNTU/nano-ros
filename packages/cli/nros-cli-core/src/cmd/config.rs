//! `nros config show --system <pkg>` — print the resolved effective config for a
//! bringup system (its typed `system.toml`) with per-value provenance.
//!
//! Phase 256 W9: the legacy `config.toml` reader (`--config <path>` on `show` /
//! `check`) is removed — `config.toml` is retired (RFC-0004 §8) and 0 examples
//! ship one. Embedded runtime config lives in the bringup's `[image.<id>]`.

use crate::orchestration::{
    cargo_metadata_schema::SystemToml, nros_config::NrosConfig, params::load_sourced_toml_values,
};
use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, eyre};
use std::path::{Path, PathBuf};

#[derive(Debug, Subcommand)]
pub enum Args {
    /// Print the resolved effective config for a bringup system (from its typed
    /// `system.toml`) with per-value provenance.
    Show(ShowArgs),
    /// Print the resolved BUILD-time knob ladder for a platform: the same
    /// table as `nros knob list --platform <p>`.
    ///
    /// Shows every knob's final value plus the rung that set it (builtin /
    /// platform / board / env).
    // phase-290 (RFC-0049); an alias of `knob list --platform` since
    // phase-569 W2c (RFC-0133 D2).
    Explain(ExplainArgs),
}

#[derive(Debug, ClapArgs)]
pub struct ShowArgs {
    /// The bringup pkg to resolve.
    ///
    /// Omit (or pass with no value) to default to the workspace's
    /// `default_system` (or the sole bringup).
    // Phase 256.
    #[arg(long = "system", num_args = 0..=1, default_missing_value = "")]
    pub system: Option<String>,

    /// Output shape. `human` (default) is the provenance report; `cmake` emits
    /// a single `set(NROS_FEATURES ...)` line for `include()` from
    /// `nano_ros_workspace()` BEFORE nano-ros is imported.
    // phase-323 W1. The cmake form exists so the C/C++ build reaches the
    // capability list through `SystemToml::capability_enabled` — the same
    // accessor the Rust facade uses — instead of re-deriving it by parsing
    // TOML in cmake, which would be the second source this phase exists to
    // remove.
    #[arg(long = "format", value_parser = ["human", "cmake"], default_value = "human")]
    pub format: String,

    /// `--format cmake`: the `[image.<id>]` being built (`-DNROS_IMAGE`). Its
    /// own `features` and `node_interfaces` join the system's, as on every
    /// other road. Absent, the `[system]` list answers.
    // Issue 2700.
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,

    /// Workspace root for resolution (default: cwd).
    #[arg(long)]
    pub workspace: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    match args {
        Args::Show(args) => show(args),
        Args::Explain(args) => explain(args),
    }
}

#[derive(Debug, ClapArgs)]
pub struct ExplainArgs {
    /// Platform name (a directory under the platforms root, e.g. `zephyr`,
    /// `bare-metal`, `freertos-lwip`).
    #[arg(long)]
    pub platform: String,

    /// Optional board package `nros-board.toml` supplying `[knobs]` deltas
    /// (the ladder's board rung). Explicit path; registry-name resolution is
    /// a follow-up.
    #[arg(long)]
    pub board_toml: Option<PathBuf>,

    /// Platforms root. Pins the search to this one directory.
    ///
    /// Default: `$NROS_PLATFORMS_DIR`, then the platform packages in the
    /// workspace, then the SDK's own platforms.
    #[arg(long)]
    pub platforms_dir: Option<PathBuf>,

    /// Workspace whose platform packages are searched (default: the current
    /// directory).
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Print only this knob's resolved value (e.g. `log.max_level`), for a
    /// build that must agree with what a build script bakes. `log.max_level`
    /// prints its INDEX (0 trace .. 6 off), not the name the table shows.
    #[arg(long, value_name = "KEY")]
    pub get: Option<String>,
}

/// phase-290 (RFC-0049) — the porter's debugging surface: every knob, its
/// final value, and WHICH ladder rung set it. Reads the same loader +
/// resolver the build scripts use (`nros_board_build::platform_config`),
/// including live env overrides, so the printout matches what the next
/// build will bake.
fn explain(args: ExplainArgs) -> Result<()> {
    let ladder = resolve_ladder(&args)?;
    if let Some(key) = &args.get {
        println!("{}", ladder_get(&ladder, key)?);
        return Ok(());
    }
    // phase-569 W2c (RFC-0133 D2): `config explain` is the older spelling of
    // `nros knob list --platform <p>`: the same resolved values and the rung
    // each came from, by knob name. It keeps its header (the platform, its
    // root, the board) and its warnings. The table it printed before named
    // each knob's environment carrier, which is not where anything is set.
    println!(
        "platform: {}   (platforms root: {})",
        args.platform,
        ladder.root.display()
    );
    if let Some(p) = &args.board_toml {
        println!("board:    {}", p.display());
    }
    if !ladder.capabilities.is_empty() {
        println!("capabilities: {}", ladder.capabilities.join(", "));
    }
    println!();
    let warnings = ladder.warnings.clone();
    let list = crate::cmd::knob::ListArgs {
        json: false,
        platform: Some(args.platform.clone()),
        board_toml: args.board_toml.clone(),
        workspace: args.workspace.clone(),
        all: false,
    };
    crate::cmd::knob::list_resolved(&list, Some(ladder))?;
    for w in &warnings {
        println!("warning: {w}");
    }
    Ok(())
}

/// `--get <key>`: one resolved value, bare. Issue 2952 -- the cmake road
/// exports `log.max_level` to C/C++ as an integer, so it is printed as its
/// index into the level names, the numbering `CONFIG_NROS_LOG_MAX_LEVEL`
/// uses too.
pub fn ladder_get(ladder: &Ladder, key: &str) -> Result<String> {
    let Some(v) = ladder.values.iter().find(|v| v.key == key) else {
        let keys: Vec<&str> = ladder.values.iter().map(|v| v.key.as_str()).collect();
        return Err(eyre!(
            "--get {key}: no such ladder knob on this platform (one of: {})",
            keys.join(", ")
        ));
    };
    if key == "log.max_level" {
        let levels = nros_board_build::platform_config::LOG_LEVELS;
        if let Some(i) = levels.iter().position(|l| *l == v.value) {
            return Ok(i.to_string());
        }
    }
    Ok(v.value.clone())
}

/// One resolved knob of the platform/board ladder: its `[knobs]` key, its
/// final value as shown, the rung that set it, and the env spelling that rung
/// reads on this platform, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LadderValue {
    pub key: String,
    pub value: String,
    pub source: &'static str,
    pub env: Option<&'static str>,
}

/// The ladder resolved for one platform (and optionally one board).
#[derive(Debug, Clone)]
pub struct Ladder {
    pub root: PathBuf,
    pub capabilities: Vec<String>,
    pub values: Vec<LadderValue>,
    pub warnings: Vec<String>,
}

/// The workspace `config explain` and `knob list --platform` search: the one
/// `--workspace` names, else the one the current directory is in. `None`
/// outside any, so only nano-ros's own packages are searched (issue 3002).
pub fn explain_workspace(args: &ExplainArgs) -> Result<Option<PathBuf>> {
    Ok(match &args.workspace {
        Some(w) => Some(w.clone()),
        None => crate::cmd::image_facts::enclosing_workspace(
            &std::env::current_dir().wrap_err("resolve cwd")?,
        ),
    })
}

/// Resolve every ladder knob for `args.platform` (phase-569 W2: shared by
/// `config explain` and `nros knob list --platform`), with this process's
/// environment as the env rung.
pub fn resolve_ladder(args: &ExplainArgs) -> Result<Ladder> {
    let ws = explain_workspace(args)?;
    let env_get = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    ladder_for(
        &args.platform,
        args.board_toml.as_deref(),
        args.platforms_dir.as_deref(),
        ws.as_deref(),
        &env_get,
    )
}

/// The platform/board ladder of `platform`, optionally over one board's
/// `[knobs]` (`board_toml`), with `env_get` as the env rung: the
/// per-platform half of [`crate::cmd::image_knobs::resolve_image_knobs`],
/// which adds the image's own rungs on top; [`resolve_ladder`] is this with
/// the process environment.
pub fn ladder_for(
    platform: &str,
    board_toml: Option<&Path>,
    platforms_dir: Option<&Path>,
    ws: Option<&Path>,
    env_get: &dyn Fn(&str) -> Option<String>,
) -> Result<Ladder> {
    use nros_board_build::platform_config::{
        BoardKnobsFile, KnobSource, PlatformsTree, registry_env,
    };

    // phase-400 W1 — a search path. An explicit --platforms-dir still pins one
    // root, because that is what it is for; otherwise the path is
    // $NROS_PLATFORMS_DIR (if set), then the workspace's platform packages,
    // then packages/platform, then config/. Issue 2293: the workspace rung is
    // the one board facts hands a build, from the same function.
    let search: Vec<PathBuf> = match platforms_dir {
        Some(d) => vec![d.to_path_buf()],
        None => {
            let repo = find_repo_root()?;
            let env = std::env::var("NROS_PLATFORMS_DIR").ok();
            // Issue 3002: the workspace rung only when there is a workspace.
            let entries = match ws {
                Some(ws) => crate::cmd::board_facts::platforms_dir_entries(env.as_deref(), ws),
                None => env
                    .iter()
                    .flat_map(|v| v.split(':'))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
            };
            PlatformsTree::default_search_path(&repo, Some(&entries.join(":")))
        }
    };
    let root = search
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("config"));
    let tree = crate::configure_stamp::load_platforms_tree(&search).map_err(|e| {
        eyre!(
            "load platforms from {}: {e}",
            search
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(":")
        )
    })?;

    let board = match board_toml {
        Some(p) => Some(BoardKnobsFile::load(p).map_err(|e| eyre!("{}: {e}", p.display()))?),
        None => None,
    };

    let caps = tree.capabilities(platform).map_err(|e| eyre!("{e}"))?;
    let capabilities: Vec<String> = caps.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut values: Vec<LadderValue> = Vec::new();

    // Each backend's tx tenant, for every backend the descriptors announce
    // (issue 1300, RFC-0071 D8). This printed `zenoh.tx.*` by name, for any
    // platform and whatever it ran. A backend is listed when the knob
    // registry has tx rows for it; the others have no such tenant.
    let mut warnings = Vec::new();
    // RFC-0071 D14 — the backends the workspace's provider scan announces;
    // outside a workspace, nano-ros's own.
    let rmws = match ws {
        Some(ws) => crate::orchestration::rmw_index::for_dir(ws)?,
        None => crate::orchestration::rmw_index::for_sdk_root_path(&find_repo_root()?)?,
    };
    for rmw in rmws.known() {
        let rmw = rmw.as_str();
        // Zenoh's rows are `zenoh.tx_*` (phase-581 W5), another backend's the
        // generic `<rmw>.tx.*`. phase-581 W9 deleted the open `[knobs.<rmw>.tx]`
        // map, so the registry is the one place a backend's tx knobs live.
        let in_registry = registry_env(&format!("{rmw}.tx"), "batch").is_some()
            || registry_env(rmw, "tx_batch").is_some();
        if !in_registry {
            continue;
        }
        let mut tx = tree
            .resolve_tx(
                rmw,
                platform,
                board.as_ref().map(|b| b.knobs.tx_for(rmw)),
                env_get,
            )
            .map_err(|e| eyre!("{e}"))?;
        warnings.extend(
            tree.capability_check(platform, &mut tx)
                .map_err(|e| eyre!("{e}"))?,
        );
        let zenoh_keys = registry_env(rmw, "tx_batch").is_some();
        let mut row = |knob: &str, value: String, source: KnobSource| {
            let key = match (zenoh_keys, knob) {
                (true, "flush_ms") => format!("{rmw}.tx_batch_flush_ms"),
                (true, _) => format!("{rmw}.tx_{knob}"),
                (false, _) => format!("{rmw}.tx.{knob}"),
            };
            values.push(LadderValue {
                key,
                value,
                source: source.as_str(),
                env: None,
            });
        };
        row("batch", tx.batch.value.to_string(), tx.batch.source);
        row(
            "split_lock",
            tx.split_lock.value.to_string(),
            tx.split_lock.source,
        );
        row(
            "flush_ms",
            tx.flush_ms.value.to_string(),
            tx.flush_ms.source,
        );
    }

    // phase-400 W6 — the executor sizing tenant. Defaults mirror
    // nros-node/build.rs, which stays the authority on how the arena is derived
    // from them; this only adds the platform and board rungs those knobs never
    // had, and makes them visible.
    let exec_defaults: &[(&str, usize)] = &[
        ("max_cbs", 4),
        ("max_sc", 8),
        ("max_nodes", 4),
        ("max_shutdown_cbs", 2),
        ("subscription_buffer_bytes", 1024),
        ("param_service_buffer_bytes", 4096),
        // The streamed-publish stage; build.rs derives it from the largest
        // published type, and 1024 is its builtin.
        ("publish_stage_bytes", 1024),
    ];
    let resolved = tree
        .resolve_executor(
            platform,
            board.as_ref().map(|b| &b.knobs.executor),
            env_get,
            exec_defaults,
        )
        .map_err(|e| eyre!("{e}"))?;

    // The two knobs whose defaults are DERIVED, not constant — which is why
    // they were missing from the table above and therefore invisible to
    // `explain`, in a report whose whole job is to say where a value came from.
    //
    // Neither derivation is duplicated here. `action_clients` defaults to the
    // resolved `max_cbs` (build.rs then clamps to it, so the default IS the
    // clamp), and `arena_size` defaults to `0`, which is the documented Kconfig
    // sentinel for "derive it" — build.rs stays the one place that knows the
    // formula, and this prints `derived` rather than a number it did not
    // compute.
    let max_cbs = resolved
        .iter()
        .find(|(n, _)| *n == "max_cbs")
        .map_or(4, |(_, r)| r.value);
    //
    // phase-448 W5 adds `backing_bytes` here for the same reason: its builtin is
    // `ExecutorSizing::DEFAULT.u64_len()`, a const only the TARGET compiler can
    // evaluate, so no number can be printed for it. `0` cannot stand in either
    // — that is this knob's documented opt-out ("emit no static"), the opposite
    // of the truth — so the rendering below asks the SOURCE rather than the
    // value.
    let derived_defaults: &[(&str, usize)] = &[
        ("action_clients", max_cbs),
        ("arena_bytes", 0),
        ("backing_bytes", 0),
    ];
    let derived = tree
        .resolve_executor(
            platform,
            board.as_ref().map(|b| &b.knobs.executor),
            env_get,
            derived_defaults,
        )
        .map_err(|e| eyre!("{e}"))?;

    for (name, r) in resolved.iter().chain(derived.iter()) {
        let unstated = *name == "backing_bytes" && r.source == KnobSource::Builtin;
        let shown = if (*name == "arena_bytes" && r.value == 0) || unstated {
            "derived".to_string()
        } else {
            r.value.to_string()
        };
        values.push(LadderValue {
            key: format!("executor.{name}"),
            value: shown.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-400 W6 — the component-runtime tenant. Defaults mirror
    // `packages/api/nros/build.rs`, which stays the authority on them.
    let runtime_defaults: &[(&str, usize)] = &[
        ("max_components", 4),
        ("component_slot_bytes", 512),
        ("max_class_instances", 2),
        ("max_cell_entities", 8),
    ];
    for (name, r) in tree
        .resolve_runtime(
            platform,
            board.as_ref().map(|b| &b.knobs.runtime),
            env_get,
            runtime_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("runtime.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-479 W5 (RFC-0102 D5) + issue 1037 — the logging tenant. The
    // defaults mirror `packages/core/nros-log/build.rs`, which stays the
    // authority on them. `max_level` is carried as an index and shown by name.
    for (name, r) in tree
        .resolve_log(
            platform,
            board.as_ref().map(|b| &b.knobs.log),
            env_get,
            &[
                ("dynamic_loggers", 16),
                ("max_level", 0),
                ("buffer_bytes", 256),
                ("early_records", 4),
                ("rosout_records", 16),
            ],
        )
        .map_err(|e| eyre!("{e}"))?
    {
        let value = if name == "max_level" {
            nros_board_build::platform_config::LOG_LEVELS
                .get(r.value)
                .map_or_else(|| r.value.to_string(), |l| (*l).to_string())
        } else {
            r.value.to_string()
        };
        values.push(LadderValue {
            key: format!("log.{name}"),
            value: value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-400 W6 — the smoltcp net tenant. Defaults mirror
    // `packages/drivers/net/nros-smoltcp/build.rs`, which stays the authority.
    // `max_udp_sockets` shows 1 here: its builtin is FEATURE-derived (4 with
    // `rtps`), and a cargo feature is not a fact this command can see.
    let net_defaults: &[(&str, usize)] = &[
        ("max_sockets", 1),
        ("max_udp_sockets", 1),
        ("buffer_bytes", 2048),
        ("connect_timeout_ms", 30_000),
        ("socket_timeout_ms", 10_000),
    ];
    for (name, r) in tree
        .resolve_net(
            platform,
            board.as_ref().map(|b| &b.knobs.net),
            env_get,
            net_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("net.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-400 W6 — the RMW static-pool tenant. Defaults mirror
    // `packages/rmw/cffi/build.rs`, which stays the authority on them.
    // `NROS_RMW_SUBSCRIBER_SLOTS` is absent on purpose: phase-412 W1 derives it.
    // Its slot WIDTH is present, because that half cannot be derived — RFC-0100
    // D5, issue 1322.
    let rmw_defaults: &[(&str, usize)] = &[
        ("max_backends", 8),
        ("max_nodes", 4),
        ("message_info_slots", 64),
        ("subscriber_slot_bytes", 1024),
    ];
    for (name, r) in tree
        .resolve_rmw(
            platform,
            board.as_ref().map(|b| &b.knobs.rmw),
            env_get,
            rmw_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("rmw.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-400 W6 — the parameter-storage tenant. Defaults mirror
    // `nros-params/build.rs`, which stays the authority on them.
    let param_defaults: &[(&str, usize)] = &[
        ("max_parameters", 32),
        ("max_name_bytes", 64),
        ("max_string_value_bytes", 256),
        ("max_array_len", 32),
        ("max_string_array_len", 32),
        ("max_byte_array_bytes", 256),
        ("max_description_bytes", 256),
        // phase-417 W4.a -- the descriptor's `additional_constraints`. DEFAULT
        // 0, unlike its sibling: the field is new, so there is no old
        // effective value to keep, and the describe reply's derived bound
        // prices capacity rather than use.
        ("max_constraints_bytes", 0),
        // phase-491 W3 -- `/parameter_events` history depth. 1 is the RTOS
        // default; a hosted build defaults to upstream's 1000 instead.
        ("events_depth", 1),
    ];
    for (name, r) in tree
        .resolve_params(
            platform,
            board.as_ref().map(|b| &b.knobs.params),
            env_get,
            param_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("params.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // Issue 2013 — the zenoh wire tenant. Its batch and fragmentation
    // builtins are COMPUTED by `nros-zpico-build`'s
    // `zenoh_buffer_config_from_env` from the platform family, and these
    // mirror that table: the hosted-style ports (posix, nuttx, threadx) take
    // 65535/65535/8192, every other port 2048/1024/1024. A serial-only link
    // lowers the unicast batch to 1500, and that is a link-set fact this
    // command cannot see. `rx_task_budget_frames` shows 0 when nothing states
    // it, which means "no budget", not "a budget of zero".
    let hosted_wire = matches!(platform, "posix" | "nuttx" | "threadx");
    let (frag, batch_uni, batch_multi) = if hosted_wire {
        (65535, 65535, 8192)
    } else {
        (2048, 1024, 1024)
    };
    let wire_defaults: &[(&str, usize)] = &[
        ("batch_unicast_bytes", batch_uni),
        ("batch_multicast_bytes", batch_multi),
        ("frag_max_bytes", frag),
        ("get_reply_buffer_bytes", 4096),
        ("get_poll_interval_ms", 10),
        ("rx_task_budget_frames", 0),
        ("rx_task_budget_rest_us", 1000),
    ];
    for (name, r) in tree
        .resolve_wire(
            platform,
            board.as_ref().map(|b| &b.knobs.zenoh),
            env_get,
            wire_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("zenoh.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // Issue 2013 — the zenoh limits tenant. Defaults mirror
    // `packages/rmw/zenoh/nros-rmw-zenoh/build.rs`. `subscriber_ring_depth`
    // can also be DERIVED from the image's sizing descriptor, below both
    // stated rungs; an image is not a fact this command has, so it shows 4.
    let limit_defaults: &[(&str, usize)] = &[
        ("keyexpr_string_bytes", 256),
        ("subscriber_ring_depth", 4),
        // issue 2207 — the client connect budget (0 = one attempt) and the
        // bool that outranks it; one resolver in nros-platform-config.
        (
            "connect_timeout_ms",
            nros_board_build::platform_config::BUILTIN_ZENOH_CONNECT_TIMEOUT_MS,
        ),
        ("connect_forever", 0),
    ];
    for (name, r) in tree
        .resolve_zenoh_limits(
            platform,
            board.as_ref().map(|b| &b.knobs.zenoh),
            env_get,
            limit_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("zenoh.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-581 W5 — the core service tenant (`[knobs.service]`), whose one
    // knob left the zenoh limits tenant: `nros-c` reads it too.
    for (name, r) in tree
        .resolve_service(
            platform,
            board.as_ref().map(|b| &b.knobs.service),
            env_get,
            &[(
                "timeout_ms",
                nros_board_build::platform_config::BUILTIN_SERVICE_TIMEOUT_MS,
            )],
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("service.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // GitHub #5979 -- the core slot pool's two classes. Defaults mirror
    // `nros-node`'s build script: a count of 0 reserves nothing.
    for (name, r) in tree
        .resolve_slot(
            platform,
            board.as_ref().map(|b| &b.knobs.slot),
            env_get,
            &[
                ("large_count", 0),
                ("large_slot_bytes", 65_536),
                ("small_count", 0),
                ("small_slot_bytes", 2_048),
            ],
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("slot.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // Issue 2013 — the XRCE tenant. Defaults mirror the `knob` rows in
    // `packages/rmw/xrce/xrce-config.txt` (MTU) and `internal.h` (history).
    let xrce_defaults: &[(&str, usize)] = &[("custom_transport_mtu", 4096), ("stream_history", 16)];
    for (name, r) in tree
        .resolve_xrce(
            platform,
            board.as_ref().map(|b| &b.knobs.xrce),
            env_get,
            xrce_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("xrce.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    // phase-400 W6 — the platform memory tenant. Defaults mirror the board
    // crate that sizes each: FreeRTOS heap_4 `ucHeap` at the `rmw-zenoh` 2 MiB,
    // and the `nros_app` task stack. Both in BYTES, which is the ladder's unit
    // and, since phase-581 W5, their one env spelling's too.
    let mem_defaults: &[(&str, usize)] =
        &[("heap_bytes", 2048 * 1024), ("app_stack_bytes", 128 * 1024)];
    for (name, r) in tree
        .resolve_memory(
            platform,
            board.as_ref().map(|b| &b.knobs.memory),
            env_get,
            mem_defaults,
        )
        .map_err(|e| eyre!("{e}"))?
    {
        values.push(LadderValue {
            key: format!("memory.{name}"),
            value: r.value.to_string(),
            source: r.source.as_str(),
            env: r.env_key,
        });
    }

    Ok(Ladder {
        root,
        capabilities,
        values,
        warnings,
    })
}

/// phase-400 W1 — the repo root itself, for building a platform SEARCH PATH.
/// Returns the ROOT, not a platforms directory: the platform path now has more
/// than one entry and the caller assembles it via `default_search_path`.
/// The SDK root [`ladder_for`] and the image resolver read platforms and
/// boards from.
pub(crate) fn sdk_root() -> Result<PathBuf> {
    find_repo_root()
}

fn find_repo_root() -> Result<PathBuf> {
    // The one SDK-root ladder (RFC-0103 D6): a checkout enclosing cwd, then
    // this binary's own SDK root — phase-517 W2, so the installed track reads
    // its shipped `config/` without a checkout.
    let cwd = std::env::current_dir().wrap_err("resolve cwd")?;
    crate::orchestration::nano_ros_root::resolve(None, &cwd).ok_or_else(|| {
        eyre!(
            "no nano-ros SDK root found (no {} above the cwd, and this `nros` has \
             no SDK root of its own) — pass --platforms-dir or set NROS_PLATFORMS_DIR",
            nros_launcher::checkout::MONOREPO_MARKER
        )
    })
}

// Phase 256 W9 — the legacy `config.toml` reader (`--config <path>` on `show`/`check`)
// is removed: `config.toml` is retired (RFC-0004 §8) and 0 examples ship one. `nros
// config show` is now the resolved-`system.toml` view only.
fn show(args: ShowArgs) -> Result<()> {
    let workspace = match args.workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("resolve cwd")?,
    };
    let system = args.system.as_deref().unwrap_or("");
    if args.format == "cmake" {
        print!(
            "{}",
            render_features_cmake(&workspace, system, args.image.as_deref())?
        );
        return Ok(());
    }
    print!("{}", render_resolved(&workspace, system)?);
    Ok(())
}

/// Resolve which bringup a command means: explicit `--system <name>`, else the
/// workspace's `default_system`, else the sole bringup.
///
/// Factored out for phase-323 W1 rather than copied: the cmake emitter and the
/// human report must agree on WHICH system they are describing, and a second
/// copy of this ladder is how they would quietly stop agreeing.
fn resolve_bringup<'a>(
    cfg: &'a NrosConfig,
    system: &str,
    workspace: &Path,
) -> Result<&'a crate::orchestration::nros_config::BringupPackageEntry> {
    if !system.is_empty() {
        return cfg.bringup_packages.get(system).ok_or_else(|| {
            match crate::pkg_index::build_pkg_index(workspace) {
                // The packages could not be listed, so "not there" is not known.
                Err(e) => e,
                Ok(_) => eyre!("no bringup pkg named '{system}' in {}", workspace.display()),
            }
        });
    }
    if let Some(default) = cfg.workspace_metadata.default_system.as_deref() {
        return cfg
            .bringup_packages
            .get(default)
            .ok_or_else(|| eyre!("default_system '{default}' is not a bringup pkg"));
    }
    if cfg.bringup_packages.len() == 1 {
        return Ok(cfg.bringup_packages.values().next().unwrap());
    }
    Err(eyre!(
        "no `--system <pkg>` given and the workspace has {} bringup pkgs (set \
         [workspace.metadata.nros].default_system or pass --system)",
        cfg.bringup_packages.len()
    ))
}

/// phase-323 W1 — emit the declared capability axes as a cmake list.
///
/// `nano_ros_workspace()` includes this BEFORE `add_subdirectory(<nano-ros>)`,
/// so `NROS_FEATURES` is populated where `nros-c` / `nros-cpp` read it
/// (`set(_caps ${NROS_FEATURES})`). Without it the workspace cache reads
/// `NROS_FEATURES:STRING=` and NO declared capability reaches the C/C++
/// build — issue 0353.
///
/// Goes through `capability_enabled`, which honours both the generic
/// `[system].features` list and the deprecated typed blocks. Emitting the
/// DECLARED names (not the cargo features) keeps the cmake side speaking the
/// same vocabulary as `nros_feature_set`'s `CAPABILITIES` argument.
fn render_features_cmake(workspace: &Path, system: &str, image: Option<&str>) -> Result<String> {
    let cfg = NrosConfig::from_workspace(workspace)
        .wrap_err_with(|| format!("load workspace at {}", workspace.display()))?;
    let entry = resolve_bringup(&cfg, system, workspace)?;
    // Issue 2700 -- the image's own capability axes, as on every road.
    let sys = &*entry.system.with_image_features(image);
    let declared: Vec<&str> = cargo_nano_ros::capability_resolver::CAPABILITIES
        .iter()
        .filter(|c| sys.capability_enabled(c.declared))
        .map(|c| c.declared)
        .collect();
    Ok(format!(
        "# GENERATED by `nros config show --format cmake` — do not edit.\n\
         # Declared capability axes of system `{}` ({}).\n\
         set(NROS_FEATURES \"{}\" CACHE STRING \"nano-ros capability axes\" FORCE)\n",
        sys.system.name,
        entry.system_toml_path.display(),
        declared.join(";"),
    ))
}

/// Phase 256 Wave 6 — print the resolved effective config for a bringup system
/// with per-value provenance. The typed `system.toml` is the SSoT both codegen
/// paths read; values resolve from it (provenance `system.toml [section]`) with
/// the built-in default as the floor. Any legacy per-package `nros.toml` overlay
/// is surfaced as DEPRECATED (provenance = the overlay file, via the Wave-0
/// `last_block_source` primitive) so the migration target is visible.
fn render_resolved(workspace: &Path, system: &str) -> Result<String> {
    use std::fmt::Write;
    let cfg = NrosConfig::from_workspace(workspace)
        .wrap_err_with(|| format!("load workspace at {}", workspace.display()))?;

    // Resolve the bringup: explicit `--system <name>`, else `default_system`,
    // else the sole bringup.
    let entry = resolve_bringup(&cfg, system, workspace)?;

    let sys = &entry.system;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Resolved config for system '{}' (bringup pkg: {})",
        sys.system.name, entry.name
    );
    let _ = writeln!(out, "# source: {}", entry.system_toml_path.display());
    let _ = writeln!(out);
    let _ = writeln!(out, "[system]");
    line(
        &mut out,
        "rmw",
        &resolved_rmw_display(sys),
        "system.toml [system]",
    );
    line(
        &mut out,
        "domain_id",
        &sys.system.domain_id.to_string(),
        "system.toml [system]",
    );
    if let Some(loc) = &sys.system.locator {
        line(&mut out, "locator", loc, "system.toml [system]");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "[capabilities]");
    // Report the EFFECTIVE state, via `capability_enabled` — the same accessor
    // the bake and the phase-315 facade consult.
    //
    // This used to read only the typed `[safety]` / `[param_services]` /
    // `[lifecycle]` blocks, so a system declaring the equivalent generic form
    //
    //     [system]
    //     features = ["safety"]
    //
    // was reported as `safety = (absent)  # default` while every consumer built
    // it as ENABLED. An audit tool that contradicts the build is worse than no
    // audit tool: it was used to conclude that ws-safety-rust declared nothing,
    // which briefly looked like phase-315 W2 had dropped a capability.
    //
    // Two sources for one axis is precisely the shape issue 0311 / phase-314
    // spent their length collapsing; this was the reporting path's copy of it.
    for (name, detail) in [
        (
            "safety",
            sys.safety
                .as_ref()
                .map(|s| format!("enabled={} crc={}", s.enabled, s.crc)),
        ),
        // `[param_services]` has no typed block any more (phase-486 W8): the
        // axis is `features`-only, so the typed column is always empty.
        ("param_services", None),
        // phase-461 W6 -- the store without the services; `features`-only.
        ("params", None),
        (
            "lifecycle",
            sys.lifecycle.as_ref().map(|l| l.autostart.clone()),
        ),
    ] {
        let typed = detail.is_some();
        // phase-556 W13 -- the list the image is built with, switch applied.
        let via_features = sys.effective_features().iter().any(|f| f == name);
        let enabled = sys.capability_enabled(name);
        // Show the typed block's detail when there is one; the generic form
        // carries no detail beyond "on", and a disabled typed block that the
        // features list re-enables must still read as enabled.
        let value = match (&detail, enabled) {
            (Some(d), _) => d.clone(),
            (None, true) => "enabled=true".to_string(),
            (None, false) => "(absent)".to_string(),
        };
        let source = match (typed, via_features) {
            (true, true) => "system.toml [<axis>] + [system] features",
            (true, false) => "system.toml [<axis>]",
            (false, true) => "system.toml [system] features",
            (false, false) => "default",
        };
        line(&mut out, name, &value, source);
    }

    // Legacy overlay audit — a per-package `nros.toml` sitting next to the bringup
    // `system.toml` is the deprecated action-at-a-distance path (RFC-0004 §3.1).
    // Name which blocks it still carries (Wave-0 `last_block_source`).
    let overlay = entry
        .system_toml_path
        .parent()
        .map(|dir| dir.join("nros.toml"))
        .filter(|p| p.is_file());
    if let Some(overlay_path) = overlay {
        let sourced = load_sourced_toml_values(std::slice::from_ref(&overlay_path))?;
        let blocks = [
            "build",
            "lifecycle",
            "param_services",
            "safety",
            "scheduling",
        ];
        let present: Vec<&str> = blocks
            .iter()
            .filter(|b| crate::orchestration::params::last_block_source(&sourced, b).is_some())
            .copied()
            .collect();
        if !present.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                // See phase-256.
                "# IGNORED overlay: {} declares [{}]",
                overlay_path.display(),
                present.join("], [")
            );
            let _ = writeln!(
                out,
                // See RFC-0004 §3.1.
                "#   the nros.toml overlay is retired (unread); declare these in the bringup \
                 system.toml and delete the file."
            );
        }
    }
    Ok(out)
}

/// `[system].rmw`, else the backend every image states, else the `zenoh`
/// default the system-level ladder ([`SystemToml::resolved_rmw`]) falls to.
fn resolved_rmw_display(sys: &SystemToml) -> String {
    match (sys.system.stated_rmw(), sys.system_or_common_rmw()) {
        (Some(r), _) => r.to_string(),
        (None, Some(r)) => format!("{r} (every image)"),
        (None, None) => "zenoh (default)".to_string(),
    }
}

fn line(out: &mut String, key: &str, value: &str, source: &str) {
    use std::fmt::Write;
    let _ = writeln!(out, "{key:<18} = {value:<28} # {source}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Issue 2952 -- `--get log.max_level` prints the INDEX the cmake road
    /// exports (the table shows the name); another key prints as shown; an
    /// unknown key is refused naming the keys there are.
    #[test]
    fn ladder_get_prints_the_log_level_as_its_index() {
        let row = |key: &str, value: &str| LadderValue {
            key: key.into(),
            value: value.into(),
            source: "board",
            env: None,
        };
        let ladder = Ladder {
            root: PathBuf::new(),
            capabilities: Vec::new(),
            values: vec![row("log.max_level", "warn"), row("log.buffer_bytes", "256")],
            warnings: Vec::new(),
        };
        assert_eq!(ladder_get(&ladder, "log.max_level").unwrap(), "3");
        assert_eq!(ladder_get(&ladder, "log.buffer_bytes").unwrap(), "256");
        let e = ladder_get(&ladder, "log.max_levle")
            .unwrap_err()
            .to_string();
        assert!(e.contains("one of: log.max_level, log.buffer_bytes"), "{e}");
    }

    /// Issue 2952 -- the board rung reaches `--get`: a board descriptor's
    /// `[knobs.log] max_level` is what the cmake road exports when nothing is
    /// exported and the image states no row (the build script's ladder).
    #[test]
    fn a_board_log_level_resolves_through_the_ladder() {
        // The env rung outranks the board's; this test is about the board.
        // The name comes from the ladder's own table, so this crate holds no
        // second literal reader of the knob (`check-knob-single-reader`).
        let env_key = nros_board_build::platform_config::log_env_key("max_level");
        assert!(
            std::env::var_os(env_key).is_none(),
            "unset {env_key} to run this test: it outranks the board rung"
        );
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("nros-board.toml");
        let ladder_for = |level: &str| {
            fs::write(&board, format!("[knobs.log]\nmax_level = \"{level}\"\n")).unwrap();
            resolve_ladder(&ExplainArgs {
                platform: "posix".into(),
                board_toml: Some(board.clone()),
                platforms_dir: None,
                workspace: Some(dir.path().to_path_buf()),
                get: None,
            })
            .unwrap()
        };
        assert_eq!(
            ladder_get(&ladder_for("warn"), "log.max_level").unwrap(),
            "3"
        );
        assert_eq!(
            ladder_get(&ladder_for("error"), "log.max_level").unwrap(),
            "4"
        );
    }

    /// phase-315 — a capability declared via the GENERIC `[system] features`
    /// list must report as enabled, not `(absent)`.
    ///
    /// `render_resolved` used to read only the typed `[safety]` /
    /// `[param_services]` / `[lifecycle]` blocks, so a system using the
    /// equivalent generic form was reported absent while every consumer built it
    /// as enabled — the audit tool contradicting the build. The bake has had
    /// `system_config_h_features_list_equivalent_to_typed_blocks` for exactly
    /// this equivalence since phase-261; the reporting path had no such test,
    /// which is why it drifted.
    #[test]
    fn render_resolved_honours_generic_features_list() {
        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("demo_bringup");
        fs::create_dir_all(&bringup).unwrap();
        fs::write(
            bringup.join("package.xml"),
            r#"<package format="3"><name>demo_bringup</name><version>0.1.0</version></package>"#,
        )
        .unwrap();
        fs::write(
            bringup.join("system.toml"),
            "[system]\nname=\"demo\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             features=[\"safety\",\"param_services\"]\n",
        )
        .unwrap();

        let out = render_resolved(dir.path(), "demo_bringup").unwrap();
        for cap in ["safety", "param_services"] {
            let row = out
                .lines()
                .find(|l| l.trim_start().starts_with(cap))
                .unwrap_or_else(|| panic!("no `{cap}` row in:\n{out}"));
            assert!(
                row.contains("enabled=true"),
                "`{cap}` declared via [system] features but reported absent: {row}"
            );
            assert!(
                row.contains("features"),
                "`{cap}` provenance should name the generic list: {row}"
            );
        }
        // Undeclared axes stay absent — the fix must not turn everything on.
        let lifecycle = out
            .lines()
            .find(|l| l.trim_start().starts_with("lifecycle"))
            .unwrap();
        assert!(lifecycle.contains("(absent)"), "{lifecycle}");
    }

    /// Phase 256 Wave 6 — `render_resolved` prints the resolved SSoT config from
    /// the typed `system.toml` with per-value provenance, and flags a sibling
    /// `nros.toml` legacy overlay (Wave-0 `last_block_source`). Uses a Path-A
    /// bringup (package.xml + system.toml, no Cargo.toml) so no `cargo metadata`
    /// runs in-test.
    #[test]
    fn render_resolved_shows_provenance_and_flags_legacy_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("demo_bringup");
        fs::create_dir_all(&bringup).unwrap();
        fs::write(
            bringup.join("package.xml"),
            r#"<package format="3"><name>demo_bringup</name><version>0.1.0</version></package>"#,
        )
        .unwrap();
        fs::write(
            bringup.join("system.toml"),
            "[system]\nname=\"demo\"\nrmw=\"cyclonedds\"\ndomain_id=5\n\
             [safety]\ncrc=true\n[lifecycle]\nautostart=\"active\"\n",
        )
        .unwrap();
        // A legacy overlay still carrying a [build] block — the migration target.
        fs::write(bringup.join("nros.toml"), "[build]\nprofile=\"release\"\n").unwrap();

        let out = render_resolved(dir.path(), "demo_bringup").unwrap();
        assert!(out.contains("system 'demo'"), "{out}");
        assert!(out.contains("rmw") && out.contains("cyclonedds"), "{out}");
        assert!(out.contains("domain_id") && out.contains('5'), "{out}");
        assert!(out.contains("safety") && out.contains("crc=true"), "{out}");
        assert!(out.contains("lifecycle") && out.contains("active"), "{out}");
        assert!(
            out.contains("param_services") && out.contains("(absent)"),
            "{out}"
        );
        // The ignored overlay is named with the block it carries.
        assert!(
            out.contains("IGNORED overlay") && out.contains("[build]"),
            "must flag the legacy nros.toml [build] overlay: {out}"
        );
    }

    /// No `--system` match → a clear error, not a panic.
    #[test]
    fn render_resolved_errors_on_unknown_system() {
        let dir = tempfile::tempdir().unwrap();
        let err = render_resolved(dir.path(), "nope").unwrap_err().to_string();
        assert!(err.contains("nope"), "{err}");
    }
}
