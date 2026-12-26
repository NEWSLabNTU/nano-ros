//! Watching the workspace's sources.
//!
//! The workspace root is watched alone, and each top-level directory that
//! can hold sources is watched recursively. Build output is never watched:
//! a refresh writes there, so watching it would refresh forever, and a build
//! tree is large enough to exhaust the host's watch limit.
//!
//! A source directory created at the top level while the server runs (a new
//! package dropped into the workspace) is watched from then on: the root's
//! own watch sees it appear.

use std::{
    path::{Component, Path, PathBuf},
    sync::mpsc,
};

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

/// Whether `path`, created now, is a new top-level source directory of `ws`
/// that needs a recursive watch of its own.
pub fn new_source_root(ws: &Path, kind: &EventKind, path: &Path) -> bool {
    matches!(kind, EventKind::Create(_))
        && path.parent() == Some(ws)
        && path.is_dir()
        && relevant(ws, path)
}

pub fn spawn(ws: &Path, refresh: Handle) -> Result<()> {
    let root = ws.to_path_buf();
    // notify calls the handler on its own event thread, and adding a watch
    // from there can deadlock on that same thread: new roots go to a thread
    // that owns the watcher instead.
    let (add_tx, add_rx) = mpsc::channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if matches!(ev.kind, EventKind::Access(_) | EventKind::Other) {
            return;
        }
        for p in &ev.paths {
            if new_source_root(&root, &ev.kind, p) {
                let _ = add_tx.send(p.clone());
            }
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
    // The watcher lives as long as the server, on the thread that adds the
    // roots created after start.
    std::thread::spawn(move || {
        for p in add_rx {
            if let Err(e) = watcher.watch(&p, RecursiveMode::Recursive) {
                eprintln!("nros view: watching {}: {e}", p.display());
            }
        }
    });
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

    #[test]
    fn only_a_created_top_level_source_dir_is_a_new_root() {
        let ws = tempfile::tempdir().unwrap();
        let w = ws.path();
        for d in ["pkg", "build", "pkg/sub"] {
            std::fs::create_dir_all(w.join(d)).unwrap();
        }
        std::fs::write(w.join("file.txt"), "").unwrap();
        let create = EventKind::Create(notify::event::CreateKind::Folder);
        assert!(new_source_root(w, &create, &w.join("pkg")));
        assert!(
            !new_source_root(w, &create, &w.join("build")),
            "build output"
        );
        assert!(
            !new_source_root(w, &create, &w.join("pkg/sub")),
            "already under a watch"
        );
        assert!(!new_source_root(w, &create, &w.join("file.txt")), "a file");
        let modify = EventKind::Modify(notify::event::ModifyKind::Any);
        assert!(
            !new_source_root(w, &modify, &w.join("pkg")),
            "not a creation"
        );
    }

    /// A package dropped into the workspace after start is watched: a save
    /// inside it asks for a refresh.
    #[tokio::test]
    async fn a_dir_created_after_start_is_watched() {
        let ws = tempfile::tempdir().unwrap();
        let w = ws.path().canonicalize().unwrap();
        let (handle, mut rx) = Handle::channel();
        spawn(&w, handle).unwrap();
        std::fs::create_dir(w.join("newpkg")).unwrap();
        // The creation itself asks for a refresh; wait for the watch to land.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        while rx.try_recv().is_ok() {}
        std::fs::write(w.join("newpkg/a.cpp"), "int x;").unwrap();
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;
        assert!(
            matches!(got, Ok(Some(()))),
            "no refresh for a file in a new package"
        );
    }
}
