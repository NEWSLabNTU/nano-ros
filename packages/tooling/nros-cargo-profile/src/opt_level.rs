//! An image's declared optimisation level, put over every profile it can be
//! built at.
//!
//! An image states `[image.<id>] opt_level = "z"` in its `system.toml`. The
//! value has to reach cargo's PROFILE, not a flag, so that rustc compiles at it
//! AND cargo hands every build script `OPT_LEVEL` with the same value (which is
//! what a cc-rs build of the image's C sources reads).
//!
//! Two carriers write it, and both write [`profile_overrides`]'s rows:
//!
//! * the cargo road's generated `nros-cargo.toml`, passed with `--config`;
//! * the cmake and west roads' image-env file, passed with `--config` to every
//!   cargo command they spawn.
//!
//! Both are `--config` files, which outrank the `CARGO_PROFILE_*` variables the
//! cmake road gives Corrosion for a preset's definition, so the override wins
//! key for key while the rest of the preset still applies. The cmake and west
//! roads choose the profile later, from `CMAKE_BUILD_TYPE`, so the rows name
//! EVERY profile a build may use: `dev`, `release` and each preset. cargo reads
//! a `--config` profile only for the profile it builds (and what that one
//! inherits), so a row for a profile not in use costs nothing.

use crate::{PRESETS, Setting};

/// An optimisation level cargo accepts for a profile's `opt-level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptLevel {
    /// `0`: no optimisation.
    O0,
    /// `1`: basic optimisation.
    O1,
    /// `2`: some optimisation.
    O2,
    /// `3`: all optimisation.
    O3,
    /// `"s"`: optimise for size.
    S,
    /// `"z"`: optimise for size, and also turn off loop vectorisation.
    Z,
}

impl OptLevel {
    /// Every level, in the order the refusal lists them.
    pub const ALL: [OptLevel; 6] = [
        OptLevel::O0,
        OptLevel::O1,
        OptLevel::O2,
        OptLevel::O3,
        OptLevel::S,
        OptLevel::Z,
    ];

    /// Parse a level as written in `system.toml`: `0`..`3` (a TOML integer
    /// reaches here as its decimal text), `"s"` or `"z"`. Anything else is
    /// refused, naming what cargo accepts.
    pub fn parse(value: &str) -> Result<Self, InvalidOptLevel> {
        Self::ALL
            .into_iter()
            .find(|l| l.as_str() == value)
            .ok_or_else(|| InvalidOptLevel {
                value: value.to_string(),
            })
    }

    /// The value as cargo spells it, unquoted: `"0"`..`"3"`, `"s"`, `"z"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            OptLevel::O0 => "0",
            OptLevel::O1 => "1",
            OptLevel::O2 => "2",
            OptLevel::O3 => "3",
            OptLevel::S => "s",
            OptLevel::Z => "z",
        }
    }
}

impl std::fmt::Display for OptLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::toml_literal(self.as_str()))
    }
}

/// Error from [`OptLevel::parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidOptLevel {
    /// The value as written.
    pub value: String,
}

impl std::fmt::Display for InvalidOptLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`opt_level = {:?}` is not an optimisation level cargo accepts; use one of {}",
            self.value,
            OptLevel::ALL
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

impl std::error::Error for InvalidOptLevel {}

/// Every profile an image's build may select: cargo's `dev` and `release`,
/// then each of nano-ros's [`PRESETS`].
pub fn overridable_profiles() -> impl Iterator<Item = &'static str> {
    ["dev", "release"]
        .into_iter()
        .chain(PRESETS.iter().map(|p| p.name))
}

/// The `[profile.<name>]` settings an image's declared optimisation level puts
/// over cargo's profiles, as `(profile, setting)` rows: one `opt-level` row for
/// each of [`overridable_profiles`]. Empty when the image states none, so a
/// carrier that writes these rows writes nothing and its output is unchanged.
///
/// The ONE place both carriers take the override from, so the cargo road and
/// the cmake/west roads cannot disagree on which profiles it covers.
#[must_use]
pub fn profile_overrides(opt_level: Option<OptLevel>) -> Vec<(&'static str, Setting)> {
    let Some(level) = opt_level else {
        return Vec::new();
    };
    overridable_profiles()
        .map(|profile| {
            (
                profile,
                Setting {
                    key: "opt-level",
                    value: level.as_str(),
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_cargo_accepts_parses_and_round_trips() {
        for want in OptLevel::ALL {
            assert_eq!(OptLevel::parse(want.as_str()), Ok(want));
        }
        assert_eq!(OptLevel::Z.to_string(), "\"z\"");
        assert_eq!(OptLevel::O3.to_string(), "3");
    }

    #[test]
    fn a_level_cargo_does_not_accept_is_refused_naming_the_choices() {
        for bad in ["fast", "Z", "4", "", " s", "-1"] {
            let err = OptLevel::parse(bad).unwrap_err().to_string();
            assert!(err.contains(&format!("{bad:?}")), "{err}");
            assert!(err.contains("0, 1, 2, 3, \"s\", \"z\""), "{err}");
        }
    }

    #[test]
    fn no_declared_level_overrides_nothing() {
        assert!(profile_overrides(None).is_empty());
    }

    #[test]
    fn a_declared_level_covers_dev_release_and_every_preset() {
        let rows = profile_overrides(Some(OptLevel::Z));
        let names: Vec<&str> = rows.iter().map(|(p, _)| *p).collect();
        let mut want = vec!["dev", "release"];
        want.extend(PRESETS.iter().map(|p| p.name));
        assert_eq!(names, want);
        for (_, s) in rows {
            assert_eq!((s.key, s.value), ("opt-level", "z"));
            assert_eq!(crate::toml_value(&s), "\"z\"");
        }
        let (_, s) = profile_overrides(Some(OptLevel::O1))[0];
        assert_eq!(crate::toml_value(&s), "1");
    }
}
