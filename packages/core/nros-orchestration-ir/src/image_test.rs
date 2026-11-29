// RFC-0146 D1/D2 (phase-578 W6.a).
//! `[image.<id>.test]` -- what an image's console must show for it to pass
//! as a test, and the exit code its target must end with where it reports
//! one.
//!
//! Parsed one way for both readers: the typed `system.toml` schema in
//! `nros-cli-core` holds an [`ImageTest`] on its image block, and the leaf
//! walker ([`crate::leaf_system`]) reads the raw table through [`parse_test`].
//! The keys are `nros run`'s grading flags with the same meaning; the CLI
//! lowers a checked table into the same grading those flags fill, so a key
//! and its flag cannot come to mean different things.
//!
//! The table belongs to one image. `[image_defaults.test]` is refused
//! ([`refuse_defaults_test`]): an expectation is about one program's output,
//! and a shared one would assert it of images that never print it.

use serde::{Deserialize, Serialize};

/// `[image.<id>.test]`, as written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageTest {
    /// Lines of text. Each must appear on some console line, in any order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect: Vec<String>,
    /// As `expect`, with regular expressions over one console line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect_regex: Vec<String>,
    /// Text that fails the test the moment a console line contains it, before
    /// or after the expectation is met.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbid: Vec<String>,
    /// As `forbid`, with regular expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbid_regex: Vec<String>,
    /// Once the expectation is met, keep watching this many seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<f64>,
    /// Seconds to the expectation, or to the target's end for a test that
    /// states only `exit`. Past it, the test fails. `None`: `nros test`'s
    /// default, 60.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
    /// The exit code the target must end with, where it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
}

// Every number is checked finite by `validate`, so equality is total on the
// values a checked table can hold.
impl Eq for ImageTest {}

impl ImageTest {
    /// Whether the table states a console expectation (`expect` or
    /// `expect_regex`).
    #[must_use]
    pub fn has_expectation(&self) -> bool {
        !self.expect.is_empty() || !self.expect_regex.is_empty()
    }

    /// Check the stated facts. `id` is the image id.
    ///
    /// # Errors
    ///
    /// A table that could never fail (no expectation and no `exit`), a
    /// `settle` with no expectation to settle after, an empty pattern, or a
    /// `settle` / `timeout` that is not a positive number of seconds.
    pub fn validate(&self, id: &str) -> Result<(), String> {
        let at = format!("[image.{id}.test]");
        if !self.has_expectation() && self.exit.is_none() {
            return Err(format!(
                "{at} states neither an expectation (`expect`, `expect_regex`) nor an \
                 `exit` code, so it could never fail: add the console line the image \
                 must print, or the code it must exit with"
            ));
        }
        if self.settle.is_some() && !self.has_expectation() {
            return Err(format!(
                "{at}: `settle` keeps watching after the expectation is met, and the \
                 table states none (`expect` or `expect_regex`)"
            ));
        }
        for (key, list) in [
            ("expect", &self.expect),
            ("expect_regex", &self.expect_regex),
            ("forbid", &self.forbid),
            ("forbid_regex", &self.forbid_regex),
        ] {
            if list.iter().any(String::is_empty) {
                return Err(format!(
                    "{at}: `{key}` holds an empty string, which every console line matches"
                ));
            }
        }
        for (key, value) in [("settle", self.settle), ("timeout", self.timeout)] {
            if let Some(s) = value
                && !(s.is_finite() && s > 0.0)
            {
                return Err(format!(
                    "{at}: `{key} = {s}` must be a positive number of seconds"
                ));
            }
        }
        Ok(())
    }
}

/// `[image.<id>.test]` from an image's raw table (the leaf road), checked.
/// `None` when the image states no test.
///
/// # Errors
///
/// An unknown key, a value of the wrong type, or what [`ImageTest::validate`]
/// refuses.
pub fn parse_test(image: Option<&toml::Table>, id: &str) -> Result<Option<ImageTest>, String> {
    let Some(v) = image.and_then(|t| t.get("test")) else {
        return Ok(None);
    };
    let test: ImageTest = v
        .clone()
        .try_into()
        .map_err(|e| format!("[image.{id}.test]: {e}"))?;
    test.validate(id)?;
    Ok(Some(test))
}

/// The refusal for `[image_defaults.test]`.
#[must_use]
pub fn defaults_test_message() -> String {
    "`[image_defaults.test]` is not allowed: a test states what ONE image's console \
     must show, and a shared one would assert it of images that never print it. \
     Write it as `[image.<id>.test]` on the image it is about"
        .to_string()
}

/// Refuse a `test` table in `[image_defaults]`.
///
/// # Errors
///
/// [`defaults_test_message`] when the table holds one.
pub fn refuse_defaults_test(defaults: Option<&toml::Table>) -> Result<(), String> {
    match defaults {
        Some(d) if d.contains_key("test") => Err(defaults_test_message()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(text: &str) -> toml::Table {
        toml::from_str(text).expect("test toml")
    }

    #[test]
    fn a_stated_expectation_is_read_with_its_grading_keys() {
        let t = image(
            "board = \"linux\"\n[test]\nexpect = [\"Publishing: 'Hello World: 1'\"]\n\
             forbid = [\"panicked\"]\nsettle = 0.5\ntimeout = 30\n",
        );
        let test = parse_test(Some(&t), "linux").unwrap().expect("a test");
        assert_eq!(test.expect, ["Publishing: 'Hello World: 1'"]);
        assert_eq!(test.forbid, ["panicked"]);
        assert_eq!(test.settle, Some(0.5));
        assert_eq!(test.timeout, Some(30.0));
        assert_eq!(test.exit, None);
    }

    #[test]
    fn an_image_with_no_test_table_has_no_test() {
        let t = image("board = \"linux\"\n");
        assert_eq!(parse_test(Some(&t), "linux").unwrap(), None);
        assert_eq!(parse_test(None, "linux").unwrap(), None);
    }

    #[test]
    fn exit_alone_is_a_test_of_a_program_that_runs_to_completion() {
        let t = image("[test]\nexit = 0\n");
        let test = parse_test(Some(&t), "a").unwrap().expect("a test");
        assert_eq!(test.exit, Some(0));
        assert!(!test.has_expectation());
    }

    #[test]
    fn a_table_that_could_never_fail_is_refused() {
        let t = image("[test]\nforbid = [\"panicked\"]\ntimeout = 5\n");
        let e = parse_test(Some(&t), "a").unwrap_err();
        assert!(
            e.contains("[image.a.test]") && e.contains("could never fail"),
            "{e}"
        );
    }

    #[test]
    fn settle_without_an_expectation_is_refused() {
        let t = image("[test]\nexit = 0\nsettle = 2\n");
        let e = parse_test(Some(&t), "a").unwrap_err();
        assert!(e.contains("`settle`"), "{e}");
    }

    #[test]
    fn a_non_positive_or_non_finite_duration_is_refused() {
        for bad in [
            "timeout = 0",
            "timeout = -1",
            "settle = nan",
            "timeout = inf",
        ] {
            let t = image(&format!("[test]\nexpect = [\"x\"]\n{bad}\n"));
            let e = parse_test(Some(&t), "a").unwrap_err();
            assert!(e.contains("positive number of seconds"), "{bad}: {e}");
        }
    }

    #[test]
    fn an_empty_pattern_is_refused() {
        let t = image("[test]\nexpect = [\"\"]\n");
        let e = parse_test(Some(&t), "a").unwrap_err();
        assert!(e.contains("empty string"), "{e}");
    }

    #[test]
    fn an_unknown_key_is_refused_naming_the_table() {
        // `expects` for `expect`: a dropped key would be a test that asserts
        // nothing and passes.
        let t = image("[test]\nexpects = [\"x\"]\n");
        let e = parse_test(Some(&t), "a").unwrap_err();
        assert!(e.contains("[image.a.test]") && e.contains("expects"), "{e}");
    }

    #[test]
    fn a_test_in_image_defaults_is_refused_naming_the_per_image_table() {
        let d = image("rmw = \"zenoh\"\n[test]\nexpect = [\"x\"]\n");
        let e = refuse_defaults_test(Some(&d)).unwrap_err();
        assert!(
            e.contains("[image_defaults.test]") && e.contains("[image.<id>.test]"),
            "{e}"
        );
        assert!(refuse_defaults_test(Some(&image("rmw = \"zenoh\"\n"))).is_ok());
        assert!(refuse_defaults_test(None).is_ok());
    }
}
