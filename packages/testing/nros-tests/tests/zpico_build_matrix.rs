//! Phase 136 E2E.1 + E2E.7 — `zpico-sys` build-matrix gate.
//!
//! E2E.1 — assert the prebuilt POSIX fixture archive contains
//! the `_z_f_link_*` symbol set the platform's `link.*` policy
//! resolves to. Pre-136 the per-RTOS branches in `build.rs` each
//! had their own symbol-set; post-136 the single
//! `build_zenoh_pico_unified` produces them from manifest data.
//! Symbol-set drift = regression.
//!
//! E2E.7 — `cmake` is not in `zpico-sys`'s closure in `Cargo.lock`.
//! Phase 136.3 deleted the `cmake = "0.1"` dep; this guards against
//! it sneaking back in via a transitive dep or revert.
//!
//! The matrix is intentionally narrow on the test runner. The
//! host-runnable POSIX archive is built by `just build-test-fixtures`
//! at `build/zenoh-fixture-posix/`; cross-compile builds for FreeRTOS
//! / NuttX / ThreadX / Zephyr embedded targets are covered by their
//! per-platform `just <plat> build-fixtures` recipes. Re-running any of
//! those builds inside nextest would double CI wall-clock for no extra
//! coverage.

use std::{path::PathBuf, process::Command};

/// E2E.7 — assert `cmake = "0.1"` is gone from `zpico-sys`'s dep
/// graph, and name the path that brought it back if it returns.
///
/// Read from the root `Cargo.lock`, never from `cargo tree` (#6270):
/// resolution takes cargo's package-cache lock, so at test time the
/// answer waited on whichever concurrent cargo build held it — 60 s
/// against 0.067 s solo in a gate. The lock records every package's
/// resolved dependencies under ALL features, so this closure is a
/// superset of `cargo tree`'s default-feature graph: stricter, and a
/// file read.
#[test]
fn zpico_sys_has_no_cmake_dep() {
    let lock_path = nros_tests::project_root().join("Cargo.lock");
    let text = std::fs::read_to_string(&lock_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", lock_path.display()));
    let path = lock_dep_path(&text, "zpico-sys", "cmake")
        .unwrap_or_else(|e| panic!("{}: {e}", lock_path.display()));
    assert!(
        path.is_none(),
        "Phase 136.3 deleted the `cmake = \"0.1\"` build-dep from \
         zpico-sys. It came back via: {}",
        path.unwrap_or_default().join(" -> ")
    );
}

/// The first dependency path from `from` to `to` in a `Cargo.lock`, or
/// `None` when `to` is not in `from`'s closure. A lock entry spells a
/// dependency `name` or `name version [source]`; the name is the first word.
fn lock_dep_path(lock: &str, from: &str, to: &str) -> Result<Option<Vec<String>>, String> {
    let doc: toml::Table = lock.parse().map_err(|e| format!("not TOML: {e}"))?;
    let packages = doc
        .get("package")
        .and_then(|p| p.as_array())
        .ok_or("no [[package]] array")?;
    let mut deps: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for pkg in packages {
        let name = pkg
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or("a [[package]] without a name")?;
        let entry = deps.entry(name.to_string()).or_default();
        for dep in pkg
            .get("dependencies")
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(word) = dep.as_str().and_then(|d| d.split_whitespace().next()) {
                entry.push(word.to_string());
            }
        }
    }
    if !deps.contains_key(from) {
        return Err(format!("`{from}` is not in the lock"));
    }
    let mut parent: std::collections::BTreeMap<String, String> = Default::default();
    let mut queue = std::collections::VecDeque::from([from.to_string()]);
    let mut seen = std::collections::BTreeSet::from([from.to_string()]);
    while let Some(name) = queue.pop_front() {
        if name == to {
            let mut path = vec![name.clone()];
            let mut at = name;
            while let Some(up) = parent.get(&at) {
                path.push(up.clone());
                at = up.clone();
            }
            path.reverse();
            return Ok(Some(path));
        }
        for dep in deps.get(&name).into_iter().flatten() {
            if seen.insert(dep.clone()) {
                parent.insert(dep.clone(), name.clone());
                queue.push_back(dep.clone());
            }
        }
    }
    Ok(None)
}

/// Negative control: the walk finds a transitive `cmake` and names the
/// path, so a green `zpico_sys_has_no_cmake_dep` is a finding, not a
/// walk that can never match.
#[test]
fn lock_dep_path_names_a_transitive_cmake() {
    let lock = r#"
version = 4

[[package]]
name = "zpico-sys"
version = "0.6.0"
dependencies = ["cc", "helper 0.1.0"]

[[package]]
name = "helper"
version = "0.1.0"
dependencies = ["cmake 0.1.54 (registry+https://github.com/rust-lang/crates.io-index)"]

[[package]]
name = "cmake"
version = "0.1.54"

[[package]]
name = "cc"
version = "1.0.0"
"#;
    assert_eq!(
        lock_dep_path(lock, "zpico-sys", "cmake").unwrap(),
        Some(vec!["zpico-sys".into(), "helper".into(), "cmake".into()])
    );
    let without = lock.replace(r#"dependencies = ["cmake 0.1.54 (registry+https://github.com/rust-lang/crates.io-index)"]"#, "");
    assert_eq!(lock_dep_path(&without, "zpico-sys", "cmake").unwrap(), None);
    assert!(lock_dep_path(lock, "nope", "cmake").is_err());
}

fn prebuilt_posix_archive() -> PathBuf {
    for profile in ["release", "debug"] {
        let archive = nros_tests::build_dir(nros_tests::kind::ZENOH_FIXTURE_POSIX, &[])
            .join(profile)
            .join("libnros_rmw_zenoh_staticlib.a");
        if archive.is_file() {
            return archive;
        }
    }
    // Issue 0034 — the zenoh-posix fixture archive is built by
    // `just build-zenoh-posix-fixture` / `build-test-fixtures`. Absent, it FAILS
    // in every run (issue 1758 retired the light tier's opt-out).
    nros_tests::unmet!(
        "POSIX zenoh staticlib fixture not built. Run `just build-test-fixtures` \
         or `just build-zenoh-posix-fixture` first; searched {}",
        nros_tests::build_dir(nros_tests::kind::ZENOH_FIXTURE_POSIX, &[]).display()
    );
}

/// E2E.1 — POSIX platform archive built through the unified cc-rs path
/// emits the canonical link-feature symbols. The archive is prebuilt by
/// the fixture stage so `just test-all` does not compile it inside the
/// test body.
#[test]
fn zpico_posix_archive_carries_link_feature_symbols() {
    let archive = prebuilt_posix_archive();

    // POSIX's `LinkPolicy` enables tcp / udp_unicast / udp_multicast,
    // disables serial / ws / bluetooth / raweth / tls (link-tls is
    // opt-in). `_z_f_link_tcp` and friends are the cc-rs-emitted
    // weak symbol markers zenoh-pico uses to gate link backends —
    // they must be present (defined or external-ref) in the archive
    // for the link backend to compile in.
    let nm = Command::new("nm")
        .arg("--defined-only")
        .arg(&archive)
        .output()
        .expect("nm failed to spawn");
    if !nm.status.success() {
        panic!(
            "nm exited non-zero on {}. Stderr:\n{}",
            archive.display(),
            String::from_utf8_lossy(&nm.stderr)
        );
    }
    let nm_out = String::from_utf8_lossy(&nm.stdout);

    // Phase 134/136 contract — every transport's `*_open` /
    // `*_close` / `*_read` / `*_send` quartet must be defined in
    // the archive when `link.<transport>` is on per the POSIX
    // policy. Picking the open symbol per transport is enough to
    // catch the "transport silently disabled" regression — Phase
    // 134's symbol-parity gate covers the wrapper/impl matching
    // case so this test stays narrow.
    for sym in [
        // zenoh-pico 1.9 spells the link ABI `_z_<transport>_<op>`
        // (phase-508).
        "_z_tcp_open",
        "_z_udp_unicast_open",
        "_z_udp_multicast_open",
    ] {
        assert!(
            nm_out.contains(sym),
            "expected `{}` defined in {} (POSIX link.tcp / link.udp_*\
             policy is on), but it's missing. nm output sample:\n{}",
            sym,
            archive.display(),
            // Trim to a manageable error message — first 40 lines
            // of nm output is plenty for grep-style diagnosis.
            nm_out.lines().take(40).collect::<Vec<_>>().join("\n")
        );
    }
}
