// RFC-0140 D10 (phase-581 W15).
//! The build note for an image with no process environment.
//!
//! An embedded image (FreeRTOS, ThreadX, Zephyr on hardware or QEMU, bare
//! metal, Zephyr `native_sim` too) reads no environment: what its build
//! states is the value. A ROS 2 user exports `ROS_DOMAIN_ID` and expects the
//! image to follow it, as a stock node would. So `nros build` and
//! `nros configure`, for an image whose board has no process environment
//! (the board descriptor's `process_env` fact), check the build's shell for
//! every RESPECT `env` row of the registry and print, once per variable and
//! image:
//!
//! ```text
//! note: ROS_DOMAIN_ID=5 is set in this shell, but image `talker`
//!       (board mps2-an385) has no process environment: it uses
//!       system.toml's domain_id=7. Change system.toml to change it.
//! ```
//!
//! An image whose board has an environment gets nothing here: the running
//! process reads the variable itself.

use std::{collections::BTreeSet, sync::Mutex};

/// What the image states for a row's statement: the `system.toml` key and its
/// value, where the build knows it.
pub struct Stated<'a> {
    /// `domain_id`, `locator`, `rmw` (the row's `stated` key).
    pub key: &'a str,
    /// The image's value, `None` when the image states none.
    pub value: Option<String>,
}

/// The notes for one image, in registry order, one per RESPECT row whose
/// variable `env` finds set. `stated(key)` answers what the image states for a
/// row's statement key. A patterned row (`NROS_BRIDGE_<N>_*`) names no single
/// variable and is not checked.
#[must_use]
pub fn notes(
    image: &str,
    board: &str,
    env: &dyn Fn(&str) -> Option<String>,
    stated: &dyn Fn(&str) -> Option<Stated<'static>>,
) -> Vec<String> {
    let mut out = Vec::new();
    for row in nros_zephyr_build::ENV_ROWS {
        if row.disposition != nros_zephyr_build::EnvDisposition::Respect || row.pattern {
            continue;
        }
        let Some(value) = env(row.name) else {
            continue;
        };
        let uses = match row.stated.and_then(|k| stated(k).map(|s| (k, s))) {
            Some((
                _,
                Stated {
                    key,
                    value: Some(v),
                },
            )) => format!("it uses system.toml's {key}={v}. Change system.toml to change it."),
            Some((k, Stated { value: None, .. })) => format!(
                "it uses its built-in value, since system.toml states no {k}. State {k} \
                 in system.toml to change it."
            ),
            None => match row.stated {
                Some(k) => {
                    format!("it uses what its build states for {k}. Change that to change it.")
                }
                None => "it uses its built-in value.".to_string(),
            },
        };
        out.push(format!(
            "note: {}={value} is set in this shell, but image `{image}` (board {board}) \
             {NO_PROCESS_ENV}: {uses}",
            row.name
        ));
    }
    out
}

/// The note's words that say the image does not read the variable: every
/// note carries them, and nothing else `nros` prints does.
pub const NO_PROCESS_ENV: &str = "has no process environment";

/// Every variable [`notes`] checks: the registry's RESPECT rows, patterned
/// rows left out.
pub fn respect_variables() -> impl Iterator<Item = &'static str> {
    nros_zephyr_build::ENV_ROWS
        .iter()
        .filter(|r| r.disposition == nros_zephyr_build::EnvDisposition::Respect && !r.pattern)
        .map(|r| r.name)
}

/// The (image, variable) pairs this process already noted, so a build that
/// plans an image twice (an implicit configure, then the build) says it once.
static SAID: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());

/// Print [`notes`] on stderr, each at most once per process for its image.
pub fn print_once(image: &str, lines: &[String]) {
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for line in lines {
        let var = line
            .strip_prefix("note: ")
            .and_then(|l| l.split_once('='))
            .map_or_else(|| line.clone(), |(v, _)| v.to_string());
        if said.insert((image.to_string(), var)) {
            eprintln!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stated(key: &str) -> Option<Stated<'static>> {
        match key {
            "domain_id" => Some(Stated {
                key: "domain_id",
                value: Some("7".into()),
            }),
            "locator" => Some(Stated {
                key: "locator",
                value: None,
            }),
            _ => None,
        }
    }

    #[test]
    fn a_set_respect_row_is_noted_with_the_stated_value() {
        let env = |n: &str| (n == "ROS_DOMAIN_ID").then(|| "5".to_string());
        let got = notes("talker", "mps2-an385", &env, &stated);
        assert_eq!(
            got,
            vec![
                "note: ROS_DOMAIN_ID=5 is set in this shell, but image `talker` (board \
                 mps2-an385) has no process environment: it uses system.toml's domain_id=7. \
                 Change system.toml to change it."
                    .to_string()
            ]
        );
    }

    #[test]
    fn nothing_set_is_nothing_noted() {
        assert!(notes("talker", "mps2-an385", &|_| None, &stated).is_empty());
    }

    #[test]
    fn an_unstated_value_and_an_ignored_row_read_as_they_are() {
        let env =
            |n: &str| matches!(n, "NROS_LOCATOR" | "ROS_LOCALHOST_ONLY").then(|| "x".to_string());
        let got = notes("talker", "b", &env, &stated);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].contains("NROS_LOCATOR=x")
                && got[0].contains("since system.toml states no locator"),
            "{got:?}"
        );
    }
}
