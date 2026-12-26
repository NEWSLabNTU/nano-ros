//! Watching the workspace's sources.
//!
//! The workspace root is watched alone, and each top-level directory that
//! can hold sources is watched recursively. Build output is never watched:
//! a refresh writes there, so watching it would refresh forever, and a build
//! tree is large enough to exhaust the host's watch limit.

use std::path::{Component, Path};

use eyre::{Result, WrapErr};
use notify::{EventKind, RecursiveMode, Watcher};

use crate::refresh::Handle;

/// Directories that hold build output, tools' state or nothing of the
/// system's, wherever they appear.
const IGNORED: &[&str] = &[
    "build",
    "install",
    "log",
    "target",
    "node_modules",
    "generated",
];

/// Whether a change at `path` can change what the view shows.
pub fn relevant(ws: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(ws) else {
        return false;
    };
    rel.components().all(|c| match c {
        Component::Normal(s) => {
            let s = s.to_string_lossy();
            !s.starts_with('.') && !IGNORED.contains(&s.as_ref()) && !s.ends_with('~')
        }
        _ => true,
    })
}

pub fn spawn(ws: &Path, refresh: Handle) -> Result<()> {
    let root = ws.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if matches!(ev.kind, EventKind::Access(_) | EventKind::Other) {
            return;
        }
        if ev.paths.iter().any(|p| relevant(&root, p)) {
            refresh.request();
        }
    })
    .wrap_err("nros view: starting the file watcher")?;
    watcher
        .watch(ws, RecursiveMode::NonRecursive)
        .wrap_err_with(|| format!("nros view: watching {}", ws.display()))?;
    for e in std::fs::read_dir(ws)?.flatten() {
        let p = e.path();
        if p.is_dir() && relevant(ws, &p) {
            watcher
                .watch(&p, RecursiveMode::Recursive)
                .wrap_err_with(|| format!("nros view: watching {}", p.display()))?;
        }
    }
    // The watcher lives as long as the server.
    std::mem::forget(watcher);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_relevant_and_build_output_is_not() {
        let ws = Path::new("/w");
        assert!(relevant(ws, Path::new("/w/src/pkg/src/main.cpp")));
        assert!(relevant(
            ws,
            Path::new("/w/src/bringup/launch/system.launch.xml")
        ));
        assert!(relevant(ws, Path::new("/w/system.toml")));
        assert!(!relevant(ws, Path::new("/w/build/nros/view/x.json")));
        assert!(!relevant(ws, Path::new("/w/src/pkg/target/x")));
        assert!(!relevant(
            ws,
            Path::new("/w/src/pkg/generated/std_msgs/lib.rs")
        ));
        assert!(!relevant(ws, Path::new("/w/.cache/x")));
        assert!(!relevant(ws, Path::new("/w/src/pkg/.main.cpp.swp")));
        assert!(!relevant(ws, Path::new("/w/src/pkg/main.cpp~")));
        assert!(!relevant(ws, Path::new("/elsewhere/a.cpp")));
    }
}
