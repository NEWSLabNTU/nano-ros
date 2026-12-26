//! `nros view` (GitHub #7849, RFC-0151 D10 "The live design viewer").
//!
//! Serves a local, read-only page that draws the system being built: the
//! graph, the launch tree, the real-time views and the diagnostics, from the
//! file `nros dev view-data` writes (`build/nros/view/<bringup>.json`). When a
//! source file is saved it reruns `nros configure` and `nros dev view-data`
//! (both a no-op on unchanged inputs) and pushes the new view to the page.
//! It computes nothing of its own (R11).
//!
//! Started as `nros view [args]`: `nros` finds this command package and runs
//! its binary with the arguments unchanged, with `NROS_CLI` (the running
//! `nros`) and `NROS_WS_ROOT` set (RFC-0119 D7). Serves on `127.0.0.1` only.

mod editor;
mod refresh;
mod server;
mod watch;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use clap::Parser;
use eyre::{Result, WrapErr};

#[derive(Debug, Parser)]
#[command(
    name = "nros view",
    about = "Serve a live, read-only view of the system being built"
)]
struct Args {
    /// The workspace. Default: `NROS_WS_ROOT`, else the current directory.
    #[arg(long, value_name = "DIR")]
    workspace: Option<PathBuf>,

    /// The port on 127.0.0.1. Default: a free one, printed at start.
    #[arg(long, default_value_t = 0)]
    port: u16,

    /// How to open a source line, with `{file}` and `{line}` placeholders
    /// (`code -g {file}:{line}`). Default: `NROS_VIEW_EDITOR`, else `VISUAL`,
    /// else `EDITOR`.
    #[arg(long, value_name = "TEMPLATE")]
    editor: Option<String>,

    /// Serve what is already written; do not run `nros configure` or watch
    /// the sources.
    #[arg(long)]
    no_refresh: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let ws = match args
        .workspace
        .or_else(|| std::env::var_os("NROS_WS_ROOT").map(PathBuf::from))
    {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("reading the current directory")?,
    };
    let ws = ws
        .canonicalize()
        .wrap_err_with(|| format!("nros view: no workspace at {}", ws.display()))?;
    let nros = std::env::var_os("NROS_CLI").map_or_else(
        || {
            eprintln!(
                "nros view: NROS_CLI is not set (run me as `nros view`); using `nros` from PATH"
            );
            PathBuf::from("nros")
        },
        PathBuf::from,
    );
    let editor = args
        .editor
        .or_else(|| std::env::var("NROS_VIEW_EDITOR").ok())
        .or_else(|| std::env::var("VISUAL").ok())
        .or_else(|| std::env::var("EDITOR").ok())
        .filter(|e| !e.trim().is_empty());

    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], args.port)))
        .await
        .wrap_err("nros view: binding 127.0.0.1")?;
    let port = listener.local_addr()?.port();
    let state = Arc::new(server::State::new(ws.clone(), port, editor));
    state.load_views();

    if args.no_refresh {
        state.set_status(server::Status::new(
            "ok",
            "refresh is off (--no-refresh): serving the view files as they are",
            false,
        ));
    } else {
        let refresher = refresh::spawn(state.clone(), nros);
        refresher.request();
        watch::spawn(&ws, refresher)?;
    }

    println!(
        "nros view: http://127.0.0.1:{port}/  (workspace {})",
        ws.display()
    );
    axum::serve(listener, server::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .wrap_err("nros view: serving")?;
    Ok(())
}
