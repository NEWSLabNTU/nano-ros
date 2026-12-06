//! Is this directory build output? — one predicate, every dirwalk.
//!
//! Several places walk a user's workspace looking for sources and must not
//! descend into build output: the metadata source hash, `nros check-workspace`,
//! the build profiler. Each grew its own spelling, and each spelling was an
//! EXACT match on `target` / `build`.
//!
//! That is not what this repo's trees look like. The convention is a per-RMW or
//! per-board suffix — `target-zenoh`, `target-xrce`, `target-cyclonedds`,
//! `build-zenoh`, `build-workspace-fixtures-nuttx` — and none of those equal
//! `target` or `build`. So every exact-match walker descended into build output
//! and hashed (or diagnosed, or warned about) whatever cargo happened to have
//! written there.
//!
//! It surfaced in phase-338 W3 step 4: the source hash recursed into
//! `service-server/target-xrce/`, read cargo's INCREMENTAL artifacts, and died
//! on a scratch file cargo deleted from under it mid-walk —
//!
//! ```text
//! Error: read …/target-xrce/nros-fast-release/incremental/…-working/dep-graph.part.bin
//! Caused by: No such file or directory (os error 2)
//! ```
//!
//! — failing a 55-minute fixture build from a race that was pure collateral:
//! nothing under `target-*` was ever a legitimate hash input.
//!
//! Prefix-match, in one place, so the next suffix someone invents is covered
//! without a fourth copy of the list. The one place is
//! [`nros_pkg_index::is_build_output_dir`].

// The predicate lives in `nros-pkg-index`, the leaf crate every walk can
// reach (the package index and the provider scan included), so there is one
// list rather than one per crate.
pub use nros_pkg_index::is_build_output_dir;
