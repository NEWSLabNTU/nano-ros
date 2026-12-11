//! Parse every `.idl` under the given directories and report each file the
//! parser refuses, with its error. Exits non-zero when any is refused.
//!
//! The on-demand half of the parser's coverage check: the committed samples
//! (`tests/idl_samples/`) run in every test lane, and this runs over a whole
//! installed ROS 2 share directory where one exists.
//!
//!     cargo run -p rosidl-parser --example idl-sweep -- /opt/ros/jazzy/share

use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "idl") {
            out.push(path);
        }
    }
}

fn main() {
    let dirs: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if dirs.is_empty() {
        eprintln!("usage: idl-sweep <dir>...");
        std::process::exit(2);
    }
    let mut files = Vec::new();
    for dir in &dirs {
        collect(dir, &mut files);
    }
    files.sort();
    let mut refused = 0usize;
    for file in &files {
        let src = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) => {
                println!("{}: cannot read: {e}", file.display());
                refused += 1;
                continue;
            }
        };
        if let Err(e) = rosidl_parser::parse_idl_file(&src) {
            println!("{}:{}: {}", file.display(), e.line, e.message);
            refused += 1;
        }
    }
    println!(
        "idl-sweep: {} of {} file(s) parsed",
        files.len() - refused,
        files.len()
    );
    if files.is_empty() || refused > 0 {
        std::process::exit(1);
    }
}
