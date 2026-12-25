//! Issue 1662 — `nros ws west-leaf-sizing`: a standalone Zephyr RUST leaf's
//! derived sizes, for the west configure that builds it.
//!
//! A Zephyr Rust leaf (`examples/zephyr/rust/*`) calls no `nano_ros_entry()`,
//! so neither of the two things an ENTRY image gets on the west road reaches
//! it: the entity-inventory fragment the module's knob resolver reads as rung 3
//! (`<build>/nros/entity_inventory.cmake`), and the sizing descriptor named to
//! cargo (issue 1407). Since issue 1603 split its component into a
//! host-buildable node package, the metadata probe DOES answer for it — and
//! nothing read that answer, so its pools stayed at Kconfig / crate defaults.
//!
//! This verb is the ONE derivation both lanes size from. It composes the
//! leaf's inventory exactly as the cargo-leaf road does
//! ([`crate::leaf_entity_env::inventory_for_leaf`] plus the monitor rows), then
//! renders it twice:
//!
//! * the C lane — the fragment `nros_resolve_knobs()` already loads, written
//!   at `--output-cmake`, so the resolver gains a SOURCE, not a second ladder;
//! * the Rust lane — the sizing descriptor, written under `--build-dir` by the
//!   cargo road's own writer ([`crate::sizing_descriptor::write_for_leaf`]),
//!   whose path is printed as `NROS_SIZING_DESCRIPTOR=<path>` for the
//!   configure to put on both cargo commands.
//!
//! Every probe sidecar read is printed as an `input <path>` line, so the
//! configure registers it and a probe that changes re-runs the configure. A
//! `basis <what>` line names what the inventory was read from, for the
//! configure's status line.
//!
//! Issue 2086 — a C/C++ Zephyr application with a `system.toml` (a ported
//! ament workspace, typically) has no probe sidecars; what it creates is what
//! its `[[component]] entities` declare, or its census (`entities =
//! "census"`). The SAME composer the `find_package(nano_ros)` road sizes from
//! ([`crate::cmd::sizing_descriptor::leaf_declaration`]) answers, and the two
//! renderings are the ones above.
//!
//! A directory that is neither prints nothing and exits 0: the module calls
//! this for every application, and an entry image or a leaf that declares
//! nothing is a normal answer, not an error.

use std::{collections::BTreeMap, path::PathBuf};

use clap::Args as ClapArgs;
use eyre::{Result, WrapErr, eyre};

#[derive(Debug, ClapArgs)]
pub struct WestLeafSizingArgs {
    /// The west APPLICATION directory (`APPLICATION_SOURCE_DIR`).
    #[arg(long, value_name = "DIR")]
    pub leaf: PathBuf,

    /// The west build directory. The descriptor lands at
    /// `<build-dir>/nros/sizing/<image>.toml`.
    #[arg(long, value_name = "DIR")]
    pub build_dir: PathBuf,

    /// Write the entity-inventory fragment the knob resolver loads here.
    #[arg(long, value_name = "PATH")]
    pub output_cmake: PathBuf,

    /// The rustc triple this image builds for, when the configure knows it.
    /// Absent, the descriptor's `[target]` facts are refused rather than read
    /// off this host — a Zephyr board is not the host.
    #[arg(long, value_name = "TRIPLE")]
    pub target_triple: Option<String>,

    /// The nano-ros checkout (board catalog). Defaults to the one this binary
    /// resolves.
    #[arg(long, value_name = "DIR")]
    pub nano_ros_path: Option<PathBuf>,

    /// The image this configure builds (`-DNROS_IMAGE`).
    ///
    /// A leaf states one image per RMW, and the descriptor's backend-dependent
    /// rows (`registration_path`) are about the one that links. Absent, the
    /// leaf's own rule picks (one image, or `[system] default_images`).
    // phase-481 W3.
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,
}

pub fn run(args: WestLeafSizingArgs) -> Result<()> {
    // phase-447 A2 — the shared nano-ros-root ladder, as `board-facts` asks it.
    let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &args.leaf)
        .ok_or_else(|| eyre!("{}", crate::orchestration::nano_ros_root::not_found_help()))?;
    let Some(mut img) =
        crate::cmd::leaf_settings::resolve_west_image(&args.leaf, &root, args.image.as_deref())?
    else {
        return run_declared_leaf(&args);
    };
    // The configure, not the board catalog, knows the triple of a Zephyr build
    // (west picks it from `-b`), and an absent one must not read as "host".
    img.target = args.target_triple.clone().or(img.target);
    let leaf = img.leaf.clone();
    let who = "west-leaf-sizing";

    // ---- ONE inventory ----------------------------------------------------
    let (mut inv, unprobeable) = crate::leaf_entity_env::inventory_for_leaf(&leaf)
        .wrap_err_with(|| format!("{}: entity inventory", leaf.display()))?;
    if !unprobeable.is_empty() {
        eprintln!(
            "{who}: {}: un-probeable component(s) skipped: {}",
            leaf.display(),
            unprobeable.join(", ")
        );
    }
    crate::leaf_entity_env::with_leaf_frame(&leaf, Some(img.image_id.as_str()), &mut inv);
    // phase-462 W6c -- the board's per-frame receive cost, so a read-task
    // budget in the fragment derives with the same `c` the descriptor does.
    inv.set_board_rx_cost(img.rx_cost);
    crate::sizing_descriptor::report_rx_arrival(&inv, who)?;

    // ---- the C lane: the fragment rung 3 reads ---------------------------
    // Written even for an EMPTY inventory: `to_cmake` then states a refusal
    // and no `NROS_DERIVED_*` number, which is what the placeholder said too.
    if let Some(dir) = args.output_cmake.parent() {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    }
    crate::atomic_file::atomic_write(&args.output_cmake, &inv.to_cmake())
        .map_err(|e| eyre!("write `{}`: {e}", args.output_cmake.display()))?;

    // ---- the Rust lane: the descriptor ------------------------------------
    // Only when the inventory says something: an all-refused descriptor moves
    // the `[meta] basis` every consumer guards on in order to say nothing
    // (phase-454 W12's control, held on every road).
    if !inv.is_empty() {
        let facts = crate::cmd::board_facts::resolve(&leaf, &root, None, Some(&img.board), &|k| {
            std::env::var(k).ok()
        })
        .map_err(|e| eyre!("{}: board facts for `{}`: {e}", leaf.display(), img.board))?;
        let path_env: BTreeMap<String, PathBuf> = facts
            .into_iter()
            .filter(|(_, v)| {
                let p = std::path::Path::new(v);
                p.is_absolute() && p.exists()
            })
            .map(|(k, v)| (k, PathBuf::from(v)))
            .collect();
        let written =
            crate::sizing_descriptor::write_for_leaf(&img, &path_env, &args.build_dir, who)?;
        println!(
            "{}={}",
            nros_sizing_descriptor::DESCRIPTOR_ENV,
            written.path.display()
        );
    }

    println!("basis probe sidecars");

    // ---- what the configure must watch ------------------------------------
    for dir in std::iter::once(leaf.join("metadata")).chain(
        crate::orchestration::workspace::root_path_dep_packages(&leaf)
            .into_iter()
            .map(|p| p.join("metadata")),
    ) {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            println!("input {}", f.display());
            // GitHub #7683 -- and the launch variant sidecars the reader folds.
            let mut variants: Vec<PathBuf> =
                std::fs::read_dir(nros_orchestration_ir::sidecar_variants::variants_dir(&f))
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "json"))
                    .collect();
            variants.sort();
            for v in variants {
                println!("input {}", v.display());
            }
        }
    }
    println!(
        "input {}",
        leaf.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
            .display()
    );
    Ok(())
}

/// Issue 2086 — the C/C++ branch: a Zephyr application with no cargo package
/// whose `system.toml` declares its entities (or takes them from its census).
///
/// A leaf that declares nothing gets nothing written, which is exactly what it
/// got before this branch existed: no fragment, no descriptor, Kconfig
/// defaults.
fn run_declared_leaf(args: &WestLeafSizingArgs) -> Result<()> {
    let leaf = &args.leaf;
    if !leaf
        .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
        .is_file()
        || crate::cmd::sizing_descriptor::is_cargo_leaf(leaf)
    {
        return Ok(());
    }
    let crate::cmd::sizing_descriptor::LeafDeclaration {
        system,
        inventory,
        census_backed,
        // A leaf's declaration never refuses its census this way (issue 2806
        // is the owned-entry road's).
        census_refused: _,
    } = crate::cmd::sizing_descriptor::leaf_declaration(leaf, args.image.as_deref())?;
    let Some(inv) = inventory else {
        return Ok(());
    };
    let who = "west-leaf-sizing";
    crate::sizing_descriptor::report_rx_arrival(&inv, who)?;

    // ---- the C lane: the fragment rung 3 reads ---------------------------
    if let Some(dir) = args.output_cmake.parent() {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    }
    crate::atomic_file::atomic_write(&args.output_cmake, &inv.to_cmake())
        .map_err(|e| eyre!("write `{}`: {e}", args.output_cmake.display()))?;

    // ---- the Rust lane: the descriptor ------------------------------------
    // The image this configure builds decides the backend, as on the Rust
    // branch: `-DNROS_IMAGE` when stated, else the leaf's own rule.
    let image = match args.image.as_deref() {
        Some(id) => nros_orchestration_ir::leaf_system::read_image(leaf, id)
            .map_err(|e| eyre!(e))?
            .unwrap_or(system),
        None => system,
    };
    let entry = image.image.clone().unwrap_or_else(|| "app".to_string());
    let road = "a Zephyr C/C++ leaf";
    let written =
        crate::sizing_descriptor::write_for_model(&crate::sizing_descriptor::ModelImage {
            build_dir: &args.build_dir,
            entry: &entry,
            wiring: crate::sizing_descriptor::Wiring::Composed(&inv),
            target_triple: args.target_triple.clone(),
            host_build: false,
            heap_budget_bytes: None,
            rmw: image.rmw.clone(),
            bound_inventories: &[],
            horizon: if census_backed {
                crate::sizing_descriptor::ModelHorizon::for_leaf_census(road)
            } else {
                crate::sizing_descriptor::ModelHorizon::for_leaf_declaration(road)
            },
        })?
        .ok_or_else(|| {
            eyre!(
                "{}: a composed inventory wrote no descriptor",
                leaf.display()
            )
        })?;
    println!(
        "{}={}",
        nros_sizing_descriptor::DESCRIPTOR_ENV,
        written.path.display()
    );

    println!(
        "basis {}",
        if census_backed {
            "census"
        } else {
            "system.toml declaration"
        }
    );

    // ---- what the configure must watch ------------------------------------
    // The census is an input -- through its DIGEST (phase-530 W6, RFC-0120
    // D7): the census build step re-takes the census on every source edit,
    // and only a re-take that counts other entities moves the digest, so a
    // body edit re-runs no configure and an added endpoint re-runs exactly
    // one. Naming the census file itself re-ran it on every re-take.
    if census_backed {
        println!(
            "input {}",
            crate::cmd::entity_census::census_digest_path(
                &crate::cmd::entity_census::leaf_census_path(leaf)
            )
            .display()
        );
    }
    println!(
        "input {}",
        leaf.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
            .display()
    );
    Ok(())
}
