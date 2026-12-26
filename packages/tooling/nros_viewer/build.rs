//! Embed the page: this package's own `assets/` and play_launch's vendored
//! web stack (Preact, htm, signals, cytoscape, ELK and their licences),
//! read from the play_launch submodule nano-ros pins, so the two viewers run
//! the same files and there is no copy to drift (RFC-0151 D10).
//!
//! Of the vendored directory, only the files its `THIRD_PARTY_LICENSES`
//! notice names are embedded, plus the notice itself (GitHub #7850): what the
//! binary carries is then exactly what the release SBOM lists
//! (`scripts/lib/vendored_js.py`, which reads the same notice) and what the
//! shipped notice covers. A file the notice names but the directory lacks
//! stops the build.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

/// play_launch's vendored stack, relative to this package.
const VENDOR: &str = "../../cli/third-party/play_launch/src/play_launch/src/web/assets/js/vendor";

fn files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let served = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if p.is_dir() {
            files(&p, &served, out);
        } else {
            out.push((served, p));
        }
    }
}

/// The notice beside the vendored files, and the files it names on its
/// `Files:` lines (GitHub #7850).
const NOTICE: &str = "THIRD_PARTY_LICENSES";

fn noticed(vendor: &Path) -> Vec<String> {
    let path = vendor.join(NOTICE);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "nros_viewer: cannot read {} ({e}); run \
             `git submodule update --init packages/cli/third-party/play_launch`",
            path.display()
        )
    });
    let mut names: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Files:"))
        .flat_map(|rest| rest.split(','))
        .map(|f| f.trim().to_owned())
        .filter(|f| !f.is_empty())
        .collect();
    assert!(
        !names.is_empty(),
        "nros_viewer: {} names no file on a `Files:` line",
        path.display()
    );
    names.push(NOTICE.to_owned());
    names.sort();
    names.dedup();
    names
}

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let own = here.join("assets");
    let vendor = here.join(VENDOR);
    println!("cargo:rerun-if-changed={}", own.display());
    println!("cargo:rerun-if-changed={}", vendor.display());

    let mut all = Vec::new();
    files(&own, "", &mut all);
    for name in noticed(&vendor) {
        let path = vendor.join(&name);
        assert!(
            path.is_file(),
            "nros_viewer: {} names {name}, which is not in {}",
            NOTICE,
            vendor.display()
        );
        all.push((format!("js/vendor/{name}"), path));
    }

    let mut src = String::from("/// Every file the page serves: (path under `/assets/`, bytes).\n");
    src.push_str("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for (served, path) in &all {
        let abs = path.canonicalize().unwrap();
        writeln!(
            src,
            "    ({served:?}, include_bytes!({:?})),",
            abs.display().to_string()
        )
        .unwrap();
    }
    src.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("assets.rs");
    std::fs::write(out, src).unwrap();
}
