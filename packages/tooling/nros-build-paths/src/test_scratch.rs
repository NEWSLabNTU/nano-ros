//! The one scratch directory this crate's unit tests use.
//!
//! No `tempfile`: this crate has no dev-dependencies, and adding one would
//! move `Cargo.lock` for a test helper. The guard is a few lines.
//!
//! Every test that writes to disk takes a [`Scratch`] and holds it for the
//! test's length: dropping it removes the tree, also when the test panics.
//! A directory named straight under the temp dir and never removed outlives
//! every run that made it, and those added up to tens of thousands of
//! entries on one host.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

/// A fresh directory under the temp dir, removed when dropped.
///
/// The name carries the pid and a per-process counter, so two tests (or two
/// test binaries) never share one. The path is canonical, so a test that
/// compares paths it built against paths a resolver returns sees one
/// spelling.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "nros-build-paths-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    /// A directory under the scratch that answers "yes" to
    /// [`crate::checkout_root_of`]: it holds the checkout marker.
    pub(crate) fn checkout(&self, name: &str) -> PathBuf {
        let root = self.0.join(name);
        let marker = root.join(crate::CHECKOUT_MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "[package]\nname = \"nros-core\"\n").unwrap();
        root
    }
}

impl std::ops::Deref for Scratch {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for Scratch {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
