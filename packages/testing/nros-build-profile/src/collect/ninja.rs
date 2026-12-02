//! `.ninja_log` collector — covers west (Zephyr), cmake (C/C++), idf.py (esp32).
//!
//! ninja writes `build*/.ninja_log` with no opt-in. Format (v5/v6): a header
//! line `# ninja log vN` then tab-separated rows
//! `start_ms  end_ms  mtime  output  command_hash`. Duration is `end - start`
//! in milliseconds; `start_ms` is relative to the build's first edge.

use std::{collections::BTreeMap, path::Path};

use crate::{
    collect::Collected,
    model::{Backend, Kind, RawUnit},
};

/// Discover and parse the newest `.ninja_log` under `dir` (searches `dir` and
/// any `build*/` subdirectory, one level deep).
pub fn collect(dir: &Path) -> Collected {
    let Some(log) = find_ninja_log(dir) else {
        return Collected::default();
    };
    match std::fs::read_to_string(&log) {
        Ok(text) => {
            let mut c = parse(&text);
            c.backend = Some(detect_driver(log.parent().unwrap_or(dir)));
            c
        }
        Err(e) => Collected {
            notes: vec![format!("ninja: could not read {}: {e}", log.display())],
            ..Default::default()
        },
    }
}

/// Locate a `.ninja_log`: prefer `dir/build*/.ninja_log`, fall back to
/// `dir/.ninja_log`. When several exist, pick the most recently modified.
fn find_ninja_log(dir: &Path) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    let direct = dir.join(".ninja_log");
    if direct.is_file() {
        candidates.push(direct);
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "build" || n.starts_with("build"))
            {
                let log = p.join(".ninja_log");
                if log.is_file() {
                    candidates.push(log);
                }
            }
        }
    }
    candidates
        .into_iter()
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Parse `.ninja_log` text into one unit **per edge**.
///
/// A single ninja edge with multiple outputs writes one log line per output,
/// all sharing the same `(start, end, command_hash)`. Counting each line would
/// multiply the edge's time by its output count (a corrosion cargo edge emits a
/// `.a` + a stamp + generated headers — 4 lines, one 20 s build). We key by
/// `(start, end, cmdhash)` so each edge is counted once, and classify the edge
/// from the union of its outputs. Last write per edge key wins (rebuild rows).
pub fn parse(text: &str) -> Collected {
    // Pass 1: latest row per output. `.ninja_log` is append-only across builds,
    // so an output rebuilt in N sessions has N rows; the last (chronological)
    // line is the freshest. Overwriting keeps it and drops stale prior rows.
    let mut latest: BTreeMap<String, (u64, u64, String)> = BTreeMap::new();
    let mut notes = Vec::new();
    let mut skipped = 0usize;

    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split('\t');
        match (f.next(), f.next(), f.next(), f.next()) {
            (Some(start), Some(end), Some(_mtime), Some(output)) => {
                let cmdhash = f.next().unwrap_or("").to_string();
                match (start.parse::<u64>(), end.parse::<u64>()) {
                    (Ok(s), Ok(e)) if e >= s => {
                        latest.insert(output.to_string(), (s, e, cmdhash));
                    }
                    _ => skipped += 1,
                }
            }
            _ => skipped += 1,
        }
    }
    if skipped > 0 {
        notes.push(format!("ninja: skipped {skipped} malformed row(s)"));
    }

    // Pass 2: collapse the latest rows into edges. One edge's outputs share the
    // same (start, end, cmdhash), so this counts each edge once.
    let mut edges: BTreeMap<(u64, u64, String), Vec<String>> = BTreeMap::new();
    for (output, key) in latest {
        edges.entry(key).or_default().push(output);
    }

    let units = edges
        .into_iter()
        .map(|((s, e, _hash), outputs)| {
            let (kind, name) = classify_edge(&outputs);
            RawUnit {
                name,
                kind,
                dur_s: (e - s) as f64 / 1000.0,
                start_s: s as f64 / 1000.0,
                is_native: matches!(kind, Kind::Compile | Kind::Link),
            }
        })
        .collect::<Vec<_>>();

    Collected {
        deep: !units.is_empty(),
        units,
        backend: None,
        notes,
    }
}

/// Classify a whole ninja edge from the union of its outputs, and pick a
/// representative name. A Rust/corrosion build (a `*_cargo_build` stamp or an
/// `.rlib`) is attributed to **compile** even though it also emits a `.a`, so
/// the long cargo time isn't mislabeled as link.
fn classify_edge(outputs: &[String]) -> (Kind, String) {
    let kind = if outputs.iter().any(|o| is_rust_build(o)) {
        Kind::Compile
    } else if outputs.iter().any(|o| ext_kind(o) == Kind::Link) {
        Kind::Link
    } else if outputs.iter().any(|o| ext_kind(o) == Kind::Compile) {
        Kind::Compile
    } else if outputs.iter().any(|o| ext_kind(o) == Kind::Codegen) {
        Kind::Codegen
    } else {
        Kind::Other
    };
    // Name from the most informative output: a real artifact for link/compile,
    // else the first output's basename.
    let pick = outputs
        .iter()
        .find(|o| ext_kind(o) == kind)
        .or_else(|| outputs.iter().find(|o| is_rust_build(o)))
        .or_else(|| outputs.first())
        .map(|s| s.as_str())
        .unwrap_or("");
    (kind, basename(pick))
}

/// A corrosion/cargo edge — detected by name token OR output path.
///
/// Name tokens cover the corrosion stamp conventions (`<crate>_cargo_build` on
/// Zephyr, `_cargo-build_<crate>` on native cmake). But some targets carry no
/// token (nuttx's `nros-nuttx-ffi`), so we also recognise a cargo **output
/// path** — a `cargo-target/` dir, or a `<target-triple>/release|debug/` binary
/// (issue 0073). That keeps the dominant Rust FFI build in `compile`, not `other`.
fn is_rust_build(output: &str) -> bool {
    let base = Path::new(output)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(output);
    if base.contains("cargo_build") || base.contains("cargo-build") || base.ends_with(".rlib") {
        return true;
    }
    looks_like_cargo_output(output)
}

/// `true` when the path is a cargo build artifact: under a `cargo-target/` dir,
/// or a `release`/`debug` profile dir immediately under a target-triple dir
/// (e.g. `…/armv7a-nuttx-eabihf/release/nros-nuttx-ffi`). The triple test
/// (≥ 2 dashes) avoids matching a plain `build/release/app` C output.
fn looks_like_cargo_output(output: &str) -> bool {
    let comps: Vec<&str> = output.split('/').filter(|c| !c.is_empty()).collect();
    if comps.contains(&"cargo-target") {
        return true;
    }
    comps
        .windows(2)
        .any(|w| matches!(w[1], "release" | "debug") && w[0].matches('-').count() >= 2)
}

/// Stage implied by a single output's extension.
fn ext_kind(output: &str) -> Kind {
    let ext = Path::new(output)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "o" | "obj" | "lo" => Kind::Compile,
        "a" | "lib" | "elf" | "so" | "dll" | "dylib" | "bin" | "hex" | "out" | "axf" => Kind::Link,
        // Generated headers / sources are codegen artifacts.
        "h" | "hpp" | "hh" | "hxx" => Kind::Codegen,
        _ => Kind::Other,
    }
}

fn basename(output: &str) -> String {
    Path::new(output)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(output)
        .to_string()
}

/// Heuristically identify the ninja driver from marker files in the build dir.
fn detect_driver(build_dir: &Path) -> Backend {
    // Zephyr (west) bakes a `zephyr/` subdir and a Kconfig `.config`.
    if build_dir.join("zephyr").is_dir() || build_dir.join("zephyr").join(".config").is_file() {
        return Backend::NinjaWest;
    }
    // ESP-IDF writes `project_description.json` + `config/sdkconfig.json`.
    if build_dir.join("project_description.json").is_file()
        || build_dir.join("config").join("sdkconfig.json").is_file()
    {
        return Backend::NinjaIdf;
    }
    if build_dir.join("CMakeCache.txt").is_file() {
        // Distinguish a Zephyr cache that lacks the zephyr/ dir.
        if let Ok(cache) = std::fs::read_to_string(build_dir.join("CMakeCache.txt"))
            && cache.contains("ZEPHYR_BASE")
        {
            return Backend::NinjaWest;
        }
        return Backend::NinjaCmake;
    }
    Backend::Ninja
}
