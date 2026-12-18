//! `nros trace markers`: the trace events the executor emits, the layout of
//! each event's argument, and the contract rules a violation event names.
//!
//! A project that decodes a capture (a safety island's trace reader)
//! used to regex the executor's sources for the marker ids and the rule table.
//! The table is DATA now: `data/trace-markers.json` in the checkout and in the
//! SDK root (`nros locate nano-ros`), held to the executor's consts by the
//! `shipped_table` unit test in `nros-node`. This verb prints that same file,
//! compiled in, so the CLI and the SDK it ships with cannot disagree.

// #6097.

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, eyre};
use serde_json::Value;

use crate::cmd::frame::{self, Table};

/// The `--json` schema name. Adding a key keeps the version; removing or
/// renaming one is a new version. The table itself carries the file's own
/// integer `schema`, unchanged.
pub const MARKERS_SCHEMA: &str = "nros.trace.markers.v1";

/// The table, as the SDK root ships it.
const TABLE: &str = include_str!("../../../../../data/trace-markers.json");

/// The path of the table inside an SDK root (or a checkout).
pub const TABLE_PATH: &str = "data/trace-markers.json";

#[derive(Debug, Subcommand)]
pub enum Args {
    /// List the executor's trace markers: each id, what its argument holds,
    /// and the contract rules a violation marker names
    Markers(MarkersArgs),
    /// Decode a captured trace (`nros run --trace`): the timeline, then each
    /// callback's runs and durations, at the capture's clock resolution
    Show(ShowArgs),
}

#[derive(Debug, ClapArgs)]
pub struct ShowArgs {
    /// The capture file (`<image>.trace` beside the run's logs)
    pub file: std::path::PathBuf,
    /// Print one JSON object instead of text
    #[arg(long)]
    pub json: bool,
}

/// `nros trace show --json`'s schema name.
pub const SHOW_SCHEMA: &str = "nros.trace.show.v1";

#[derive(Debug, ClapArgs)]
pub struct MarkersArgs {
    /// Print one JSON object instead of tables
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: Args) -> Result<()> {
    match args {
        Args::Markers(a) => markers(a),
        Args::Show(a) => show(a),
    }
}

// GitHub #7073 -- the capture's decoder, over the same compiled-in table.
fn show(args: ShowArgs) -> Result<()> {
    let bytes =
        std::fs::read(&args.file).wrap_err_with(|| format!("reading {}", args.file.display()))?;
    let d = crate::cmd::trace_decode::decode(&bytes, &table()?)
        .wrap_err_with(|| format!("decoding {}", args.file.display()))?;
    if args.json {
        return frame::print_json(
            SHOW_SCHEMA,
            "capture",
            &serde_json::to_value(&d)?,
            &[("file", serde_json::json!(args.file.display().to_string()))],
        );
    }
    print!("{}", crate::cmd::trace_decode::render(&d));
    Ok(())
}

/// The compiled-in table, parsed.
pub fn table() -> Result<Value> {
    serde_json::from_str(TABLE).wrap_err_with(|| format!("reading the compiled-in {TABLE_PATH}"))
}

fn markers(args: MarkersArgs) -> Result<()> {
    let t = table()?;
    if args.json {
        return frame::print_json(
            MARKERS_SCHEMA,
            "table",
            &t,
            &[("path", serde_json::json!(TABLE_PATH))],
        );
    }
    print!("{}", render(&t)?);
    Ok(())
}

fn list<'a>(t: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    t[key]
        .as_array()
        .ok_or_else(|| eyre!("the compiled-in {TABLE_PATH} has no `{key}` list"))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".to_string(),
        other => other.to_string(),
    }
}

/// The two tables `nros trace markers` prints.
pub fn render(t: &Value) -> Result<String> {
    let mut out = String::new();
    let mut m = Table::new(&["ID", "MARKER", "ARG", "WHAT IT IS"], "No markers.");
    for r in list(t, "markers")? {
        let mut what = text(&r["meaning"]);
        if r["status"] == "retired" {
            what = format!("(retired) {what}");
        }
        m.row(vec![
            text(&r["id"]),
            text(&r["name"]),
            text(&r["arg"]),
            what,
        ]);
    }
    let app = list(t, "reserved_ids")?
        .iter()
        .find(|r| r["owner"] == "application");
    if let Some(app) = app {
        m.footer(&format!(
            "Ids {} to {} are the application's own markers.",
            text(&app["first"]),
            text(&app["last"])
        ));
    }
    out.push_str(&m.render());
    out.push('\n');
    let mut r = Table::new(
        &["CODE", "RULE", "ENDPOINT", "MEASURED", "DECLARED"],
        "No rules.",
    );
    for row in list(t, "rules")? {
        let endpoint = match row["stand_in"].as_str() {
            Some(s) => format!("\"{s}\""),
            None => text(&row["endpoint"]),
        };
        r.row(vec![
            text(&row["code"]),
            text(&row["id"]),
            endpoint,
            text(&row["measured"]["unit"]),
            text(&row["declared"]["unit"]),
        ]);
    }
    r.footer(&format!(
        "A violation marker carries the rule's code; the next three carry the \
         FNV-1a 32 hash of the endpoint (a quoted name is the fixed string \
         hashed), the measured value and the declared bound. The same table, \
         with every field's meaning, is {TABLE_PATH} in the SDK root \
         (`nros locate nano-ros`), or `nros trace markers --json`."
    ));
    out.push_str(&r.render());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compiled_in_table_is_schema_one_and_renders() {
        let t = table().unwrap();
        assert_eq!(t["schema"], 1);
        let text = render(&t).unwrap();
        assert!(text.contains("MARKER_VIOLATION"), "{text}");
        assert!(text.contains("timer-overrun-runtime"), "{text}");
        assert!(text.contains("\"timer\""), "{text}");
    }

    #[test]
    fn the_json_frame_carries_the_file_unchanged() {
        let t = table().unwrap();
        let doc = frame::json_doc(MARKERS_SCHEMA, "table", &t, &[]).unwrap();
        assert_eq!(doc["schema"], MARKERS_SCHEMA);
        assert_eq!(doc["table"], t);
    }
}
