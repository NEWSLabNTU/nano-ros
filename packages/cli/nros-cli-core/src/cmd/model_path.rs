//! `nros model-path` — phase-330 W7.c: map the INPUT coordinates of a system
//! (`bringup dir`, launch file, launch args) to the resolved SystemModel path.
//!
//! This is the cmake bridge for the input-addressed entry spelling
//! (`nano_ros_entry(LAUNCH …)`): the mapping rule lives ONCE in
//! `nros_orchestration_ir::model_location` (shared with `nros::main!`'s
//! `launch =` arm), and cmake reaches it through this verb instead of
//! re-implementing the rule in cmake (the second-spelling drift class).
//!
//! Prints the model path a consumer should READ (the W3.b search ladder:
//! `$NROS_MODEL_DIR` → `$OUT_DIR/nros` → the committed copy) — the first
//! existing candidate, else the committed location so the error a caller
//! surfaces names the file a user can create.
//!
//! phase-460 W1 (issue 1420) -- and VERIFIES it first, through the one
//! `model_gate`. cmake takes the printed path straight into the entry bake,
//! so a model whose producer last refused, or whose inputs changed since, is
//! a refusal HERE, at configure, rather than an image derived from it.

use std::path::PathBuf;

use clap::Parser;
use eyre::{Result, WrapErr, bail};

#[derive(Debug, Parser)]
pub struct Args {
    /// The bringup package DIRECTORY (holds `system.toml` + `launch/`).
    #[arg(long = "bringup-dir", value_name = "DIR")]
    pub bringup_dir: PathBuf,

    /// Launch file name relative to `<bringup>/launch/` (default: the
    /// bringup's `[system] default_launch`, conventionally
    /// `system.launch.xml`).
    #[arg(long = "launch", value_name = "FILE")]
    pub launch: Option<String>,

    /// Launch argument binding `key=value` (repeatable).
    ///
    /// Arg-bound variants must match a `[[model]]` declaration in
    /// `system.toml`.
    // phase-330 W4.0 derive-plus-declare.
    #[arg(long = "arg", value_name = "K=V")]
    pub args: Vec<String>,

    /// The board the image runs on. When `nros sync` resolved this launch
    /// and its args once per scheduling target (its images run on several),
    /// the board picks the model resolved for its own target.
    #[arg(long = "board", value_name = "KEY")]
    pub board: Option<String>,
}

pub fn run(args: Args) -> Result<()> {
    let bringup_dir = args
        .bringup_dir
        .canonicalize()
        .wrap_err_with(|| format!("bringup dir `{}`", args.bringup_dir.display()))?;
    let mut launch_args: Vec<(String, String)> = Vec::new();
    for kv in &args.args {
        let Some((k, v)) = kv.split_once('=') else {
            bail!("--arg takes `key=value`, got `{kv}`");
        };
        launch_args.push((k.to_string(), v.to_string()));
    }
    let image = crate::orchestration::image::ImageBlock {
        board: args.board.clone(),
        launch: args.launch.clone(),
        args: launch_args.iter().cloned().collect(),
        ..Default::default()
    };
    let model_rel =
        crate::cmd::ws::image_model_rel(&bringup_dir, &image).map_err(|e| eyre::eyre!(e))?;
    // phase-460 W1 (issue 1420) -- verify at this door. A missing model with
    // no marker still prints the committed location: that is not a model whose
    // producer said no, and the consumer's own resolve-from-inputs stands (W1
    // refuses; it does not re-resolve, which would put the launch parser back
    // on the cmake path phase-296 deleted).
    let path = match crate::model_gate::verify_search(&bringup_dir, &model_rel) {
        Ok(Some(found)) => found,
        Ok(None) => {
            nros_orchestration_ir::model_location::resolve_model_path(&bringup_dir, &model_rel)
        }
        Err(refusal) => bail!("model-path: {refusal}"),
    };
    println!("{}", path.display());
    Ok(())
}
