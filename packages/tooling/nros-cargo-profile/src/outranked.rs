//! A `CARGO_PROFILE_*_OPT_LEVEL` variable for a nano-ros preset is refused,
//! not ignored.
//!
//! nano-ros defines its [`PRESETS`] where cargo ranks them ABOVE the
//! environment: the cargo road writes them into the `nros-cargo.toml` it passes
//! with `--config`, and the cmake and west roads hand Corrosion each preset's
//! definition through `cmake -E env`, which overwrites an inherited variable.
//! So `CARGO_PROFILE_NROS_MINSIZEREL_OPT_LEVEL=z` in the calling shell reached
//! no rustc, and the build said nothing. [`refuse_outranked`] stops the build
//! instead, naming the spelling that does reach cargo.
//!
//! Only `opt-level` is refused, because only it has a declared spelling to
//! name instead (`[image.<id>] opt_level`). The other preset keys are just as
//! outranked on the nros roads, but a plain `cargo --profile nros-*` in the
//! repo's root workspace does honour them (its manifest profile ranks below the
//! environment), and CI relies on that for `debug`. Refusing them waits for a
//! declared knob CI can move to.
//!
//! Only a variable that is actually outranked is refused:
//!
//! * the key must be `opt-level` and the preset must define it (every preset
//!   does; cargo ranks config per key, so a key no preset states still reaches
//!   cargo);
//! * the value must differ from the preset's. A variable holding the preset's
//!   own value changes nothing whether it is honoured or not. That is also
//!   what keeps the check from tripping on nano-ros's own output: [`crate::env`]
//!   yields exactly these values, and the shell builders export them before
//!   running further `nros` commands in the same environment.
// GitHub #7715 (this refusal); #7722 (the debuginfo knob, then every key).
//!
//! Profiles nano-ros does not own (`dev`, `release`, a user's) are the user's,
//! and their variables are never read here.

use crate::{PRESETS, Preset, Setting};

/// One variable [`refuse_outranked`] refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outranked {
    /// The variable, as set (`CARGO_PROFILE_NROS_MINSIZEREL_OPT_LEVEL`).
    pub var: String,
    /// Its value in the caller's environment.
    pub value: String,
    /// The preset it names.
    pub profile: &'static str,
    /// The profile key, as TOML spells it (`opt-level`).
    pub key: &'static str,
}

impl Outranked {
    /// The spelling that does reach cargo.
    #[must_use]
    pub fn remedy(&self) -> String {
        let v = crate::OptLevel::parse(self.value.trim())
            .map(|l| l.to_string())
            .unwrap_or_else(|_| crate::toml_literal(self.value.trim()));
        format!("state it per image in system.toml: `[image.<id>] opt_level = {v}`")
    }
}

/// Error from [`refuse_outranked`]: every outranked variable, in the order
/// the environment listed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutrankedProfileEnv {
    pub vars: Vec<Outranked>,
}

impl std::fmt::Display for OutrankedProfileEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "a cargo profile variable is set for a profile nano-ros defines, and cargo \
             would ignore it: nano-ros states that profile where cargo ranks it above \
             the environment. Unset it, and instead:"
        )?;
        for (i, o) in self.vars.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "  {}={}: {}", o.var, o.value, o.remedy())?;
        }
        Ok(())
    }
}

impl std::error::Error for OutrankedProfileEnv {}

/// The one preset key refused today (see the module docs).
const REFUSED_KEY: &str = "opt-level";

/// The environment variable cargo reads for `setting` of `preset`.
fn env_name(preset: &Preset, setting: &Setting) -> String {
    format!(
        "CARGO_PROFILE_{}_{}",
        preset.name.to_ascii_uppercase().replace('-', "_"),
        setting.key.to_ascii_uppercase().replace(['-', '.'], "_")
    )
}

/// Refuse any variable in `vars` that sets the `opt-level` of a nano-ros
/// preset to a value other than the preset's own (see the module docs for why only those).
///
/// Pure over the variables it is given: pass the CALLER's environment
/// (`std::env::vars_os()`), never one nano-ros composed for a child.
pub fn refuse_outranked<I, K, V>(vars: I) -> Result<(), OutrankedProfileEnv>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut found = Vec::new();
    for (k, v) in vars {
        let (k, v) = (k.as_ref(), v.as_ref());
        if !k.starts_with("CARGO_PROFILE_NROS_") {
            continue;
        }
        let hit = PRESETS.iter().find_map(|p| {
            p.settings
                .iter()
                .filter(|s| s.key == REFUSED_KEY)
                .find(|s| env_name(p, s) == k)
                .map(|s| (p, s))
        });
        let Some((preset, setting)) = hit else {
            continue;
        };
        if v.trim() == setting.value {
            continue;
        }
        found.push(Outranked {
            var: k.to_string(),
            value: v.to_string(),
            profile: preset.name,
            key: setting.key,
        });
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(OutrankedProfileEnv { vars: found })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refuse(vars: &[(&str, &str)]) -> Result<(), OutrankedProfileEnv> {
        refuse_outranked(vars.iter().copied())
    }

    #[test]
    fn an_outranked_opt_level_is_refused_naming_the_image_setting() {
        let err = refuse(&[("CARGO_PROFILE_NROS_MINSIZEREL_OPT_LEVEL", "z")]).unwrap_err();
        assert_eq!(err.vars.len(), 1);
        assert_eq!(err.vars[0].profile, "nros-minsizerel");
        assert_eq!(err.vars[0].key, "opt-level");
        let text = err.to_string();
        assert!(
            text.contains("CARGO_PROFILE_NROS_MINSIZEREL_OPT_LEVEL=z"),
            "{text}"
        );
        assert!(text.contains("`[image.<id>] opt_level = \"z\"`"), "{text}");
    }

    /// Every other preset key is still honoured by a plain root-workspace
    /// cargo, and CI sets `debug` that way, so it is not refused yet.
    #[test]
    fn other_preset_keys_are_not_refused_yet() {
        refuse(&[
            ("PATH", "/usr/bin"),
            ("CARGO_PROFILE_NROS_MINSIZEREL_LTO", "off"),
            ("CARGO_PROFILE_NROS_RELWITHDEBINFO_DEBUG", "0"),
            (
                "CARGO_PROFILE_NROS_RELWITHDEBINFO_BUILD_OVERRIDE_DEBUG",
                "2",
            ),
        ])
        .unwrap();
    }

    #[test]
    fn user_owned_profiles_and_unrelated_variables_are_left_alone() {
        refuse(&[
            ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "z"),
            ("CARGO_PROFILE_DEV_DEBUG", "0"),
            ("CARGO_PROFILE_MYPROFILE_OPT_LEVEL", "z"),
            ("NROS_CARGO_PROFILE", "nros-minsizerel"),
            ("OPT_LEVEL", "z"),
        ])
        .unwrap();
    }

    /// cargo ranks config per key: a key no preset defines still reaches
    /// cargo from the environment (the stack-floor walk's `STRIP`).
    #[test]
    fn a_key_the_preset_does_not_define_is_not_outranked() {
        refuse(&[
            ("CARGO_PROFILE_NROS_MINSIZEREL_STRIP", "none"),
            ("CARGO_PROFILE_NROS_MINSIZEREL_DEBUG", "2"),
        ])
        .unwrap();
    }

    /// The definition nano-ros itself exports (`nros dev profile env`, read
    /// back by a shell builder that then runs `nros` again) never trips it.
    #[test]
    fn the_presets_own_definition_is_not_refused() {
        for p in PRESETS {
            refuse_outranked(crate::env(p.name)).unwrap();
        }
    }
}
