//! Writing the levels a compilation built, for a reviewer to read.
//!
//! Each level, and the report, is written twice from one value: as text for a
//! reviewer to diff, and as JSON with a versioned schema for a tool to read.
//! Both are deterministic: every level holds its collections in a stable
//! order, so two compilations of one image write the same bytes.
//!
//! The text is stable within a release and is not an interchange format;
//! nothing should parse it. The JSON carries [`SCHEMA_VERSION`], which moves
//! whenever a field is renamed or removed.

// RFC-0151 D7 (emission) and R8 (text beside versioned JSON); M2-2 of #6327.

use crate::Compilation;
use serde_json::{Map, Value, json};

/// The version of the JSON every emitted file carries. Raised when a field
/// is renamed, removed or changes meaning; adding a field keeps it.
pub const SCHEMA_VERSION: u32 = 1;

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
            let Some(e) = Emit::ALL.into_iter().find(|e| e.name() == name) else {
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
}

/// One file to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emitted {
    /// Its file name, `<image>.<emission>.<txt|json>`.
    pub file_name: String,
    /// Its whole contents.
    pub contents: String,
}

/// Where a road writes the emissions a build asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmitTo {
    /// The directory, created when missing.
    pub dir: std::path::PathBuf,
    /// The image the files are named after.
    pub image: String,
    /// What to write, as [`Emit::parse_list`] returns it.
    pub what: Vec<Emit>,
}

impl Compilation {
    /// Write each file of [`Self::emit_files`] into `to.dir`, leaving a file
    /// whose contents are unchanged untouched, so an unchanged level keeps
    /// its timestamp. Returns the paths, in write order.
    pub fn write_emitted(&self, to: &EmitTo) -> std::io::Result<Vec<std::path::PathBuf>> {
        std::fs::create_dir_all(&to.dir)?;
        let mut paths = Vec::new();
        for f in self.emit_files(&to.image, &to.what) {
            let path = to.dir.join(&f.file_name);
            if std::fs::read(&path).ok().as_deref() != Some(f.contents.as_bytes()) {
                std::fs::write(&path, &f.contents)?;
            }
            paths.push(path);
        }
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

    /// The text of `what`: the same value as [`Self::emit_json`], laid out
    /// one fact per line for a reviewer to read and diff.
    #[must_use]
    pub fn emit_text(&self, what: Emit) -> String {
        let mut out = format!(
            "# nano-ros real-time compiler: the {} ({}), format {SCHEMA_VERSION}\n",
            what.title(),
            what.name()
        );
        out.push_str(&format!("safety: {}\n", self.safety));
        let value = self.emit_json(what);
        match &value[what.name()] {
            Value::Null => out.push_str("not built: the level above it stopped with an error\n"),
            body => write_text(&mut out, body, 0),
        }
        out
    }

    /// Both files of each emission in `what`, named after `image`.
    #[must_use]
    pub fn emit_files(&self, image: &str, what: &[Emit]) -> Vec<Emitted> {
        let mut out = Vec::new();
        for &e in what {
            out.push(Emitted {
                file_name: format!("{image}.{}.txt", e.name()),
                contents: self.emit_text(e),
            });
            let mut json = serde_json::to_string_pretty(&self.emit_json(e))
                .expect("a JSON value always serialises");
            json.push('\n');
            out.push(Emitted {
                file_name: format!("{image}.{}.json", e.name()),
                contents: json,
            });
        }
        out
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
        json!({
            "passes": self.results.names().collect::<Vec<_>>(),
            "findings": findings,
        })
    }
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
