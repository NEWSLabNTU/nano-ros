//! The type hash a type is keyed with, for the ROS edition a backend is built
//! for.
//!
//! A peer from Iron on states each type's REP-2011 hash (`RIHS01_…`) in its
//! key expressions and graph tokens. A Humble peer states the placeholder
//! [`PLACEHOLDER`]. A message generated for the image's edition already
//! carries the right hash. The runtime's own endpoints (rosout, parameter
//! events and services, lifecycle, the clock, diagnostics, the E2E companion)
//! use the runtime's committed messages, which carry the placeholder; for
//! those, [`edition_hash`] gives a backend the hash its edition's peers
//! compute.

#[path = "runtime_type_hashes.rs"]
mod table;

/// The type hash a Humble peer states: Humble has no type hashes.
pub const PLACEHOLDER: &str = "TypeHashNotSupported";

/// The RIHS01 hash an Iron or later peer computes for `type_name`, if the
/// runtime itself declares that type.
///
/// `type_name` may be spelled `pkg/msg/Name` or as the DDS name
/// `pkg::msg::dds_::Name_`.
pub fn runtime_rihs01(type_name: &str) -> Option<&'static str> {
    let (pkg, kind, name) = split(type_name)?;
    table::ROWS
        .iter()
        .find(|(key, _)| split(key) == Some((pkg, kind, name)))
        .map(|(_, digest)| *digest)
}

/// The hash an Iron or later peer keys `type_name` with: `stated`, unless it
/// is [`PLACEHOLDER`] (or empty) and the runtime declares the type, in which
/// case that type's RIHS01 hash.
///
/// A backend built for Humble does not call this; it keys the placeholder.
pub fn edition_hash<'a>(type_name: &str, stated: &'a str) -> &'a str {
    if stated.is_empty() || stated == PLACEHOLDER {
        runtime_rihs01(type_name).unwrap_or(stated)
    } else {
        stated
    }
}

/// `(package, msg|srv, Name)` of `pkg/kind/Name` or `pkg::kind::dds_::Name_`.
fn split(type_name: &str) -> Option<(&str, &str, &str)> {
    if let Some(rest) = type_name.split_once("::") {
        let (pkg, rest) = rest;
        let (kind, rest) = rest.split_once("::")?;
        let name = rest.strip_prefix("dds_::")?;
        let name = name.strip_suffix('_')?;
        return (!pkg.is_empty() && !name.is_empty()).then_some((pkg, kind, name));
    }
    let mut parts = type_name.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(pkg), Some(kind), Some(name), None) if !pkg.is_empty() && !name.is_empty() => {
            Some((pkg, kind, name))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_spellings_find_a_runtime_type() {
        let slash = runtime_rihs01("rcl_interfaces/msg/Log").expect("Log is a runtime type");
        assert_eq!(
            runtime_rihs01("rcl_interfaces::msg::dds_::Log_"),
            Some(slash)
        );
        assert!(slash.starts_with("RIHS01_"));
    }

    #[test]
    fn a_user_type_is_not_in_the_table() {
        assert_eq!(runtime_rihs01("std_msgs/msg/Int32"), None);
        assert_eq!(runtime_rihs01("not a type"), None);
    }

    /// The committed Jazzy edition snapshot of each package the table reads.
    const SNAPSHOTS: &[(&str, &str)] = &[
        (
            "diagnostic_msgs",
            include_str!(
                "../../../../docs/reference/editions/jazzy/interfaces/diagnostic_msgs/expected.toml"
            ),
        ),
        (
            "lifecycle_msgs",
            include_str!(
                "../../../../docs/reference/editions/jazzy/interfaces/lifecycle_msgs/expected.toml"
            ),
        ),
        (
            "rcl_interfaces",
            include_str!(
                "../../../../docs/reference/editions/jazzy/interfaces/rcl_interfaces/expected.toml"
            ),
        ),
        (
            "rosgraph_msgs",
            include_str!(
                "../../../../docs/reference/editions/jazzy/interfaces/rosgraph_msgs/expected.toml"
            ),
        ),
        (
            "std_msgs",
            include_str!(
                "../../../../docs/reference/editions/jazzy/interfaces/std_msgs/expected.toml"
            ),
        ),
    ];

    /// `(type, hash)` rows of a snapshot: a `[type."<name>"]` header, then its
    /// `rihs01` line.
    fn snapshot_rows(text: &str) -> impl Iterator<Item = (&str, &str)> {
        let mut lines = text.lines();
        core::iter::from_fn(move || {
            loop {
                let line = lines.next()?;
                if let Some(name) = line
                    .strip_prefix("[type.\"")
                    .and_then(|l| l.strip_suffix("\"]"))
                {
                    let digest = lines
                        .next()?
                        .strip_prefix("rihs01 = \"")?
                        .strip_suffix('"')?;
                    return Some((name, digest));
                }
            }
        })
    }

    // The table is the snapshot: every row is the snapshot's hash, and every
    // top-level type of a whole-package row set is a row. A regenerated
    // snapshot that moves a hash fails here until
    // `scripts/gen-runtime-type-hashes.py` is re-run.
    #[test]
    fn the_table_is_the_jazzy_snapshot() {
        for (key, digest) in table::ROWS {
            let (pkg, rest) = key.split_once('/').unwrap();
            let snapshot = SNAPSHOTS
                .iter()
                .find(|(p, _)| *p == pkg)
                .expect("a snapshot")
                .1;
            assert!(
                snapshot_rows(snapshot).any(|row| row == (rest, *digest)),
                "{key}: {digest} is not the Jazzy snapshot's hash"
            );
        }
        for (pkg, snapshot) in SNAPSHOTS.iter().filter(|(p, _)| *p != "std_msgs") {
            for (name, digest) in snapshot_rows(snapshot) {
                if ["_Request", "_Response", "_Event"]
                    .iter()
                    .any(|s| name.ends_with(s))
                {
                    continue;
                }
                let key = [*pkg, name].join("/");
                assert_eq!(runtime_rihs01(&key), Some(digest), "{key}");
            }
        }
        assert!(runtime_rihs01(crate::companion_layout::TYPE_NAME).is_some());
    }

    #[test]
    fn only_the_placeholder_is_replaced() {
        let log = runtime_rihs01("rcl_interfaces/msg/Log").unwrap();
        assert_eq!(edition_hash("rcl_interfaces/msg/Log", PLACEHOLDER), log);
        assert_eq!(edition_hash("rcl_interfaces/msg/Log", ""), log);
        // A stated hash is the caller's, even for a runtime type.
        assert_eq!(
            edition_hash("rcl_interfaces/msg/Log", "RIHS01_x"),
            "RIHS01_x"
        );
        // A type the runtime does not declare keeps the placeholder.
        assert_eq!(edition_hash("std_msgs/msg/Int32", PLACEHOLDER), PLACEHOLDER);
    }
}
