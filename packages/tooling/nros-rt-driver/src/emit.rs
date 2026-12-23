//! Writing the levels a compilation built, for a reviewer to read.
//!
//! Every compilation writes each level, and the report, as JSON with a
//! versioned schema: `<image>.<tir|dir|rir|report>.json`. Writing them always,
//! rather than when asked, means the files are a product of the build like
//! any other, current whenever the image is, so no request has to reach the
//! compiler and no rebuild has to be forced to answer one.
//!
//! The text a reviewer reads is rendered from those files
//! ([`render_text`]), by whoever reads them; `nros build --emit` and
//! `nros check --emit` do. Both forms are deterministic: every level holds its
//! collections in a stable order, so two compilations of one image write the
//! same bytes and render the same text.
//!
//! The text is stable within a release and is not an interchange format;
//! nothing should parse it. The JSON carries [`SCHEMA_VERSION`], which moves
//! whenever a field is renamed or removed.
//!
//! An enum value in the JSON has a stable wire name, never the Rust variant
//! name: a value without data is a snake_case string (`"declared"`), and a
//! value with data an object whose `kind` is its snake_case name
//! (`{"kind": "meets", "r_us": 2000}`). Changing a wire name moves
//! [`SCHEMA_VERSION`] like renaming a field.

// RFC-0151 D7 (emission) and R8 (text beside versioned JSON); M2-2 and M2-2b
// of #6327. M2-2b: JSON always, text rendered by the CLI.

use crate::Compilation;
use serde_json::{Map, Value, json};

/// The version of the JSON every emitted file carries. Raised when a field
/// is renamed, removed or changes meaning; adding a field keeps it. An added
/// enum value keeps it too when no reader interprets that field, and a test
/// pins that (a reader that does interpret it would misread the new value,
/// so that case raises it).
// 2: enum values took stable snake_case wire names (#6669).
// 3: an rta outcome with no bound is `unbounded` (its missing facts) or
// `refused` (a construct and a rule), never `unanalysable` (#6711).
// 4: the report lists `assumptions` (#6819). Raised for an added field, because
// an older safety report without the list would read as assuming nothing.
// 5: an assumption's `issue` is `null` for one the image states and no check
// replaces (#6767), which a reader of 4 would print as an issue number.
pub const SCHEMA_VERSION: u32 = 5;

/// Something a compilation can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Emit {
    /// The timing level.
    Tir,
    /// The dispatch level.
    Dir,
    /// The realized level.
    Rir,
    /// The compilation's findings, each at its level, and the analyses that
    /// ran.
    Report,
}

impl Emit {
    /// Every emission, in lowering order.
    pub const ALL: [Emit; 4] = [Emit::Tir, Emit::Dir, Emit::Rir, Emit::Report];

    /// Its name on the command line and in file names.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Emit::Tir => "tir",
            Emit::Dir => "dir",
            Emit::Rir => "rir",
            Emit::Report => "report",
        }
    }

    /// Parse a comma-separated list such as `tir,dir,rir,report`. The result
    /// is in lowering order with no repeats; an empty list or an unknown name
    /// is refused, naming the names there are.
    pub fn parse_list(list: &str) -> Result<Vec<Emit>, String> {
        let mut out = Vec::new();
        for name in list.split(',').map(str::trim) {
            let Some(e) = Emit::from_name(name) else {
                return Err(format!(
                    "`{name}` is not something the real-time compiler can emit; use a \
                     comma-separated list of {}",
                    Emit::ALL.map(Emit::name).join(", ")
                ));
            };
            if !out.contains(&e) {
                out.push(e);
            }
        }
        out.sort();
        Ok(out)
    }

    fn from_name(name: &str) -> Option<Emit> {
        Emit::ALL.into_iter().find(|e| e.name() == name)
    }

    /// The file a compilation writes this emission of `image` to.
    #[must_use]
    pub fn file_name(self, image: &str) -> String {
        format!("{image}.{}.json", self.name())
    }

    /// The image and emission a file name written by [`Emit::file_name`]
    /// names, or `None` for any other file.
    #[must_use]
    pub fn parse_file_name(file_name: &str) -> Option<(&str, Emit)> {
        let stem = file_name.strip_suffix(".json")?;
        let (image, what) = stem.rsplit_once('.')?;
        (!image.is_empty())
            .then_some(())
            .and(Emit::from_name(what).map(|e| (image, e)))
    }
}

/// One file to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emitted {
    /// Its file name, [`Emit::file_name`].
    pub file_name: String,
    /// Its whole contents.
    pub contents: String,
}

/// Where a road writes a compilation's levels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelsTo {
    /// The directory, created when missing.
    pub dir: std::path::PathBuf,
    /// The image the files are named after.
    pub image: String,
    /// The sha256 of the SystemModel file the levels are derived from,
    /// lowercase hex, when the road read one. The tir level records it as
    /// `model_sha256` (`null` when unknown), so a consumer that pairs the
    /// levels with a model (the trace reducer) can refuse a different one.
    // GitHub #7587.
    pub model_sha256: Option<String>,
}

impl LevelsTo {
    /// The name of the marker a run leaves while it has not yet written or
    /// cleared `image`'s levels.
    #[must_use]
    pub fn pending_file_name(image: &str) -> String {
        format!("{image}.pending")
    }

    fn pending(&self) -> std::path::PathBuf {
        self.dir.join(Self::pending_file_name(&self.image))
    }

    /// Mark this image's levels as not yet written by the run that is
    /// starting. Writing them ([`Compilation::write_levels`]) or clearing
    /// them ([`Self::clear`]) removes the mark, so a mark still there means
    /// the last run stopped before the compiler ran, and whatever levels the
    /// directory holds are from an earlier run. A reader says so rather than
    /// passing them off as current. The levels themselves are left in place,
    /// so an unchanged level keeps its timestamp.
    pub fn begin(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.pending(), "")
    }

    fn end(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.pending()) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    /// Remove any level of this image a previous compilation wrote, and the
    /// mark of [`Self::begin`]. A road whose compiler did not run this time
    /// calls it, so the directory never holds levels of a schedule the image
    /// no longer has.
    pub fn clear(&self) -> std::io::Result<()> {
        for e in Emit::ALL {
            match std::fs::remove_file(self.dir.join(e.file_name(&self.image))) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        self.end()
    }
}

impl Compilation {
    /// Write every file of [`Self::level_files`] into `to.dir`, leaving a
    /// file whose contents are unchanged untouched, so an unchanged level
    /// keeps its timestamp. Returns the paths, in lowering order.
    pub fn write_levels(&self, to: &LevelsTo) -> std::io::Result<Vec<std::path::PathBuf>> {
        std::fs::create_dir_all(&to.dir)?;
        let mut paths = Vec::new();
        for f in self.level_files_from(&to.image, to.model_sha256.as_deref()) {
            let path = to.dir.join(&f.file_name);
            if std::fs::read(&path).ok().as_deref() != Some(f.contents.as_bytes()) {
                std::fs::write(&path, &f.contents)?;
            }
            paths.push(path);
        }
        to.end()?;
        Ok(paths)
    }

    /// The JSON value of `what`. A level the compilation never built (the
    /// level above it stopped) is `null`, so a reader can tell "not built"
    /// from "built empty".
    #[must_use]
    pub fn emit_json(&self, what: Emit) -> Value {
        let body = match what {
            Emit::Tir => to_value(&self.ir.tir),
            Emit::Dir => self.ir.dir.as_ref().map_or(Value::Null, to_value),
            Emit::Rir => self.ir.rir.as_ref().map_or(Value::Null, to_value),
            Emit::Report => self.report_value(),
        };
        sorted(json!({
            "schema": format!("nros-rt-{}", what.name()),
            "version": SCHEMA_VERSION,
            "safety": self.safety,
            what.name(): body,
        }))
    }

    /// The text of `what`: [`render_text`] of [`Self::emit_json`], so it is
    /// the same text a reader renders from the written file.
    #[must_use]
    pub fn emit_text(&self, what: Emit) -> String {
        render_text(&self.emit_json(what)).expect("this compiler's own JSON always renders")
    }

    /// The JSON file of every emission, named after `image`, in lowering
    /// order, from no stated model.
    #[must_use]
    pub fn level_files(&self, image: &str) -> Vec<Emitted> {
        self.level_files_from(image, None)
    }

    /// [`Self::level_files`] for levels derived from the SystemModel file
    /// whose sha256 is `model_sha256`: the tir level records it, `null` when
    /// unknown (GitHub #7587).
    #[must_use]
    pub fn level_files_from(&self, image: &str, model_sha256: Option<&str>) -> Vec<Emitted> {
        Emit::ALL
            .into_iter()
            .map(|e| {
                let mut v = self.emit_json(e);
                if e == Emit::Tir {
                    v["model_sha256"] = model_sha256.map_or(Value::Null, |h| json!(h));
                }
                let mut json = serde_json::to_string_pretty(&sorted(v))
                    .expect("a JSON value always serialises");
                json.push('\n');
                Emitted {
                    file_name: e.file_name(image),
                    contents: json,
                }
            })
            .collect()
    }

    fn report_value(&self) -> Value {
        let findings: Vec<Value> = self
            .diagnostics
            .iter()
            .map(|d| {
                let e = d.diag.entry();
                json!({
                    "code": e.code,
                    "lint": e.lint.map(|l| l.name),
                    "level": d.level.as_str(),
                    "subject": d.subject,
                    "message": d.message,
                    "help": d.help.unwrap_or(e.remedy),
                })
            })
            .collect();
        let assumptions: Vec<Value> = self
            .assumptions()
            .iter()
            .map(|a| json!({"text": a.text, "checked": false, "issue": a.issue}))
            .collect();
        // The response-time verdicts, one entry per core, for the views to
        // read: `null` when the analysis did not run (a level above it
        // stopped). Adding the field keeps `SCHEMA_VERSION`.
        let rta = self
            .results
            .get::<Vec<nros_orchestration_ir::rta::CoreVerdicts>>("rta")
            .map_or(Value::Null, to_value);
        // GitHub #6329 (RFC-0151 M5): the chain verdicts, one entry per
        // input route, each with its judgement against the chain's
        // `max_latency`, for the waterfall view. `null` when `chain-compose`
        // did not run. Adding the field keeps `SCHEMA_VERSION`.
        let chains = self
            .results
            .get::<Vec<nros_rt_passes::chain::verdict::RouteVerdict>>("chain-compose")
            .map_or(Value::Null, |routes| {
                Value::Array(
                    routes
                        .iter()
                        .map(|r| {
                            let mut v = to_value(r);
                            v["judged"] = to_value(&r.judged());
                            v
                        })
                        .collect(),
                )
            });
        // GitHub #6330 (RFC-0151 M6): how far each stated C can grow, one
        // entry per core, for the sensitivity view. `null` when the fixed
        // point did not run. Adding the field keeps `SCHEMA_VERSION`.
        let sensitivity = self
            .results
            .get::<Option<nros_rt_passes::fixed_point::FixedPoint>>("fixed-point")
            .and_then(Option::as_ref)
            .map_or(Value::Null, |fp| to_value(&fp.sensitivity));
        json!({
            "passes": self.results.names().collect::<Vec<_>>(),
            "findings": findings,
            "assumptions": assumptions,
            "rta": rta,
            "chains": chains,
            "sensitivity": sensitivity,
        })
    }
}

/// The text of one written level: its JSON, as [`Compilation::emit_json`]
/// returns it and a compilation writes it, laid out one fact per line for a
/// reviewer to read and diff. Refused, saying why, for JSON that is not a
/// level or that a different [`SCHEMA_VERSION`] wrote.
pub fn render_text(value: &Value) -> Result<String, String> {
    let schema = value["schema"]
        .as_str()
        .ok_or("it has no `schema`, so it is not a level the real-time compiler wrote")?;
    let what = schema
        .strip_prefix("nros-rt-")
        .and_then(Emit::from_name)
        .ok_or_else(|| format!("`{schema}` is not a level the real-time compiler writes"))?;
    match value["version"].as_u64() {
        Some(v) if v == u64::from(SCHEMA_VERSION) => {}
        Some(v) => {
            return Err(format!(
                "it is format {v}, and this nros reads format {SCHEMA_VERSION}; rebuild the \
                 image with this nros to rewrite it"
            ));
        }
        None => return Err("it has no `version`".into()),
    }
    let mut out = format!(
        "# nano-ros real-time compiler: the {} ({}), format {SCHEMA_VERSION}\n",
        what.title(),
        what.name()
    );
    out.push_str(&format!("safety: {}\n", scalar(&value["safety"])));
    if let Some(h) = value["model_sha256"].as_str() {
        out.push_str(&format!("model: sha256 {h}\n"));
    }
    match &value[what.name()] {
        Value::Null => out.push_str("not built: the level above it stopped with an error\n"),
        body => write_text(&mut out, &sorted(body.clone()), 0),
    }
    Ok(out)
}

impl Emit {
    fn title(self) -> &'static str {
        match self {
            Emit::Tir => "timing level",
            Emit::Dir => "dispatch level",
            Emit::Rir => "realized level",
            Emit::Report => "report",
        }
    }
}

/// `value` with every object's keys in sorted order. serde_json keeps
/// insertion order when any crate in the build turns on its order-preserving
/// feature, so without this the CLI and the proc macro could write one level
/// in two orders.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("every level serialises: it holds no map with a non-string key")
}

/// Lay `value` out as indented `key: value` lines, an object's keys in
/// sorted order ([`sorted`]); a list's items are numbered from 0, so a
/// change to one item shows as a change to its lines alone.
fn write_text(out: &mut String, value: &Value, depth: usize) {
    let pad = "  ".repeat(depth);
    match value {
        Value::Object(map) => write_object(out, map, depth),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if is_scalar(item) {
                    out.push_str(&format!("{pad}[{i}] {}\n", scalar(item)));
                } else if is_empty(item) {
                    out.push_str(&format!("{pad}[{i}] {}\n", empty(item)));
                } else {
                    out.push_str(&format!("{pad}[{i}]\n"));
                    write_text(out, item, depth + 1);
                }
            }
        }
        scalar_value => out.push_str(&format!("{pad}{}\n", scalar(scalar_value))),
    }
}

fn write_object(out: &mut String, map: &Map<String, Value>, depth: usize) {
    let pad = "  ".repeat(depth);
    for (key, v) in map {
        if is_scalar(v) {
            out.push_str(&format!("{pad}{key}: {}\n", scalar(v)));
        } else if is_empty(v) {
            out.push_str(&format!("{pad}{key}: {}\n", empty(v)));
        } else {
            out.push_str(&format!("{pad}{key}:\n"));
            write_text(out, v, depth + 1);
        }
    }
}

fn is_scalar(v: &Value) -> bool {
    !matches!(v, Value::Object(_) | Value::Array(_))
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn empty(v: &Value) -> &'static str {
    if v.is_array() { "[]" } else { "{}" }
}

/// A scalar as one line: a string keeps its quotes only when it would read
/// as something else (empty, padded, or spanning lines).
fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "none".into(),
        Value::String(s) if s.is_empty() || s.trim() != s || s.contains('\n') || s == "none" => {
            Value::String(s.clone()).to_string()
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
