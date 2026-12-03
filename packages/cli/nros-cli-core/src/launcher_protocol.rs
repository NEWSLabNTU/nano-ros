//! The toolchain's half of the launcher handshake: refuse a launcher too old
//! for this release, by name, before doing anything else.
//!
//! A launcher outlives the toolchains it starts, so a newer toolchain can be
//! started by a launcher that predates something it relies on. Without a check
//! that shows up later as a failure that reads like the toolchain's own bug.
//!
//! The launcher states its handshake on the child it `exec`s
//! (`NROS_LAUNCHER_PROTOCOL`, beside its version in `NROS_LAUNCHER_VERSION`).
//! This release states the oldest one it accepts, [`MIN_LAUNCHER_PROTOCOL`].
//!
//! Only a process a launcher actually started is judged
//! ([`crate::orchestration::dispatch::dispatched_here`]). A launcher from
//! before the handshake sets only `NROS_TOOLCHAIN_DISPATCH`, which reads as
//! protocol 0. A toolchain run directly has no launcher, and is never judged.
//!
//! `nros self …` is answered before this check, so the remedy the refusal
//! names always runs.

// GitHub #5207; RFC-0095 D8 (the launcher works older or newer
// than what it launches). Interface agreed with the release owner 2026-12-03.

use eyre::{Result, bail};

use crate::orchestration::dispatch::{LAUNCHER_VERSION_ENV, PROTOCOL_ENV, dispatched_here};

/// The oldest launcher handshake this release accepts.
///
/// 0 accepts every launcher, including those from before the handshake. Raise
/// it in the release that starts to rely on something a launcher does before
/// the `exec`, and raise the launcher crate's `LAUNCHER_PROTOCOL` with it.
pub const MIN_LAUNCHER_PROTOCOL: u32 = 0;

/// What a launcher told the process it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launcher {
    /// Its handshake: the stated protocol, or 0 for a launcher that states
    /// none (or states something that is not a number).
    pub protocol: u32,
    /// Its version, when it states one.
    pub version: Option<String>,
}

impl Launcher {
    /// Read from the two values a launcher sets on its child.
    #[must_use]
    pub fn from_env_values(protocol: Option<&str>, version: Option<&str>) -> Self {
        Launcher {
            protocol: protocol.and_then(|p| p.trim().parse().ok()).unwrap_or(0),
            version: version.map(str::to_string).filter(|v| !v.is_empty()),
        }
    }
}

/// Refuse `launcher` when its handshake is below `min`.
///
/// `toolchain` is this release's version, for the message. The refusal names
/// both handshakes, both versions and the command that fixes it, and says that
/// no pin moves, because a user reading it has a project pinned to this
/// release and must not think the fix is to change that.
pub fn judge(min: u32, launcher: &Launcher, toolchain: &str) -> Result<()> {
    if launcher.protocol >= min {
        return Ok(());
    }
    let lv = launcher.version.as_deref().map_or_else(
        || "a launcher that does not state its version".to_string(),
        |v| format!("launcher {v}"),
    );
    bail!(
        "nano-ros {toolchain} needs launcher protocol {min} or newer, and it was started by \
         {lv}, which speaks protocol {}.\n\
         Update the launcher; no project's pin moves:\n\
         \x20   nros self update",
        launcher.protocol
    )
}

/// The check, for production: judge the launcher that started this process,
/// if one did.
pub fn check() -> Result<()> {
    let Some(dispatched_as) = dispatched_here() else {
        return Ok(());
    };
    let launcher = Launcher::from_env_values(
        std::env::var(PROTOCOL_ENV).ok().as_deref(),
        std::env::var(LAUNCHER_VERSION_ENV).ok().as_deref(),
    );
    judge(MIN_LAUNCHER_PROTOCOL, &launcher, &dispatched_as)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_from_before_the_handshake_is_protocol_zero() {
        let l = Launcher::from_env_values(None, None);
        assert_eq!(l.protocol, 0);
        assert_eq!(l.version, None);
        assert_eq!(Launcher::from_env_values(Some("x"), None).protocol, 0);
        assert_eq!(Launcher::from_env_values(Some("3\n"), None).protocol, 3);
    }

    #[test]
    fn this_release_accepts_every_launcher_shipped_so_far() {
        judge(
            MIN_LAUNCHER_PROTOCOL,
            &Launcher::from_env_values(None, None),
            "1.0.0-nros1",
        )
        .unwrap();
    }

    /// The refusal, shown by forcing a minimum of 1: a launcher from before the
    /// handshake, and one that states protocol 0 and its version.
    #[test]
    fn a_launcher_below_the_minimum_is_refused_naming_both_sides_and_the_fix() {
        let err = format!(
            "{:#}",
            judge(1, &Launcher::from_env_values(None, None), "1.0.0-nros9").unwrap_err()
        );
        assert!(err.contains("protocol 1 or newer"), "{err}");
        assert!(err.contains("speaks protocol 0"), "{err}");
        assert!(err.contains("1.0.0-nros9"), "{err}");
        assert!(err.contains("does not state its version"), "{err}");
        assert!(err.contains("nros self update"), "{err}");

        let err = format!(
            "{:#}",
            judge(
                1,
                &Launcher::from_env_values(Some("0"), Some("0.2.0")),
                "1.0.0-nros9"
            )
            .unwrap_err()
        );
        assert!(err.contains("launcher 0.2.0"), "{err}");
        assert!(err.contains("speaks protocol 0"), "{err}");
        judge(
            1,
            &Launcher::from_env_values(Some("1"), Some("0.3.0")),
            "1.0.0-nros9",
        )
        .unwrap();
    }

    /// The launcher this tree ships, and the installer that starts a release's
    /// binary the same way, both speak a handshake this release accepts.
    // The minimum is 0 today, so the first comparison is trivially true; it
    // is the one that must still hold when the minimum is raised.
    #[allow(clippy::absurd_extreme_comparisons)]
    #[test]
    fn the_shipped_launcher_and_installer_meet_the_minimum() {
        let ours = nros_launcher::LAUNCHER_PROTOCOL;
        assert!(ours >= MIN_LAUNCHER_PROTOCOL);
        let install =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/install.sh");
        let text = std::fs::read_to_string(&install).unwrap();
        let stated = text
            .lines()
            .find_map(|l| l.strip_prefix("launcher_protocol="))
            .expect("install.sh states launcher_protocol=");
        assert_eq!(
            stated.trim().parse::<u32>().unwrap(),
            ours,
            "scripts/install.sh's launcher_protocol must equal the launcher crate's LAUNCHER_PROTOCOL"
        );
    }
}
