//! How an image on a cross Linux board is linked: `[image.<id>] link`.
//!
//! A nano-ros build fact, not a SystemModel field. `static` (the default) is a
//! self-contained ELF that needs nothing on the device; `dynamic` is linked
//! against the device's C library through its dynamic loader, which is what an
//! image linking a vendor's shared libraries needs. One image never mixes the
//! two: `dynamic` switches the Rust runtime and the C/C++ link together.
// RFC-0144 D2.

use serde::{Deserialize, Serialize};

/// `[image.<id>] link = "static" | "dynamic"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkMode {
    /// A self-contained ELF: no program interpreter and no needed library.
    #[default]
    Static,
    /// Linked against the device's C library, loaded by its dynamic loader.
    Dynamic,
}

impl LinkMode {
    /// The spelling `system.toml` uses.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Dynamic => "dynamic",
        }
    }

    /// Parse the spelling `system.toml` uses; the error names both values.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "static" => Ok(Self::Static),
            "dynamic" => Ok(Self::Dynamic),
            other => Err(format!(
                "`link = \"{other}\"` is not a link mode: write `\"static\"` or `\"dynamic\"`"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_spellings_parse_and_round_trip() {
        for m in [LinkMode::Static, LinkMode::Dynamic] {
            assert_eq!(LinkMode::parse(m.as_str()), Ok(m));
        }
        assert_eq!(LinkMode::default(), LinkMode::Static);
    }

    #[test]
    fn another_spelling_is_refused_naming_both() {
        let e = LinkMode::parse("shared").unwrap_err();
        assert!(e.contains("\"static\"") && e.contains("\"dynamic\""), "{e}");
    }
}
