//! The decisions, against the live process environment. Every test uses its
//! own variable names: the once-bits and the captured log are process-global,
//! and `cargo test` runs tests in parallel.

use super::*;
use std::{
    string::{String, ToString},
    sync::Mutex,
    vec::Vec,
};

/// Every record the logger delivers, as `(severity, logger, message)`.
struct Capture;
static LINES: Mutex<Vec<(nros_log::Severity, String, String)>> = Mutex::new(Vec::new());

impl nros_log::LogSink for Capture {
    fn log(&self, r: &nros_log::Record<'_>) {
        LINES
            .lock()
            .unwrap()
            .push((r.severity, r.logger_name.to_string(), r.message.to_string()));
    }
}

static SINKS: [&dyn nros_log::LogSink; 1] = [&Capture];

fn capture() {
    nros_log::init(&SINKS);
}

/// The captured lines that mention `needle`.
fn lines_with(needle: &str) -> Vec<(nros_log::Severity, String, String)> {
    LINES
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, _, m)| m.contains(needle))
        .cloned()
        .collect()
}

fn set(name: &str, value: &str) {
    // SAFETY: each test owns its variable names; nothing else writes them.
    unsafe { std::env::set_var(name, value) };
}

fn row(name: &'static str, stated: Option<&'static str>) -> EnvRow {
    EnvRow {
        name,
        disposition: Disposition::Respect,
        stated,
        condition: None,
        instead: None,
        help: "a test row",
        silent: &[],
        retired: &[],
    }
}

/// The acceptance case: one row resolved twice in one process warns once,
/// and the second resolve still returns the environment's value.
#[test]
fn a_row_resolved_twice_warns_once() {
    capture();
    let r = row("NROS_ENV_TEST_TWICE", Some("domain_id"));
    set("NROS_ENV_TEST_TWICE", "7");
    assert_eq!(resolve(&r, Some(42u32)), Ok(Some(7)));
    assert_eq!(resolve(&r, Some(42u32)), Ok(Some(7)));
    let warned = lines_with("NROS_ENV_TEST_TWICE=7 overrides");
    assert_eq!(warned.len(), 1, "{warned:?}");
    let (sev, logger, msg) = &warned[0];
    assert_eq!(*sev, nros_log::Severity::Warn);
    assert_eq!(logger, "nros.env");
    assert_eq!(
        msg,
        "NROS_ENV_TEST_TWICE=7 overrides system.toml's domain_id=42"
    );
}

/// A statement that lives outside `system.toml` is named where it lives, by
/// the same once-per-row rule.
#[test]
fn a_statement_elsewhere_is_named_where_it_lives() {
    capture();
    let r = row("NROS_ENV_TEST_ELSEWHERE", Some("rmw_config"));
    set("NROS_ENV_TEST_ELSEWHERE", "peer");
    assert_eq!(
        resolve_from(&r, Some("client"), "the session file", "mode"),
        Ok(Some("peer"))
    );
    assert_eq!(
        resolve_from(&r, Some("client"), "the session file", "mode"),
        Ok(Some("peer"))
    );
    let warned = lines_with("NROS_ENV_TEST_ELSEWHERE=peer overrides");
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(
        warned[0].2,
        "NROS_ENV_TEST_ELSEWHERE=peer overrides the session file's mode=client"
    );
}

/// Issue 2714's grid, per row: a warning exactly when both state a value and
/// they differ; the environment wins whenever it is set.
#[test]
fn resolve_takes_the_environment_and_warns_only_on_a_difference() {
    capture();
    let r = row("NROS_ENV_TEST_SAME", Some("locator"));
    set("NROS_ENV_TEST_SAME", "tcp/s:2");
    assert_eq!(resolve(&r, Some("tcp/s:2")), Ok(Some("tcp/s:2")));
    assert_eq!(resolve::<&str>(&r, None), Ok(Some("tcp/s:2")));
    assert!(lines_with("NROS_ENV_TEST_SAME").is_empty());

    let unset = row("NROS_ENV_TEST_UNSET", Some("locator"));
    assert_eq!(resolve(&unset, Some("tcp/s:2")), Ok(Some("tcp/s:2")));
    assert_eq!(resolve::<&str>(&unset, None), Ok(None));

    for (e, st, want) in [
        (None, None, None),
        (Some(5), None, None),
        (None, Some(7), None),
        (Some(7), Some(7), None),
        (Some(5), Some(7), Some((5, 7))),
    ] {
        assert_eq!(overrides(e, st), want, "env {e:?}, stated {st:?}");
    }
}

#[test]
fn a_malformed_integer_is_an_error_and_an_empty_one_is_unset() {
    let r = row("NROS_ENV_TEST_BAD_INT", Some("domain_id"));
    set("NROS_ENV_TEST_BAD_INT", "abc");
    assert_eq!(
        resolve(&r, Some(1u32)),
        Err(Malformed {
            name: "NROS_ENV_TEST_BAD_INT"
        })
    );
    set("NROS_ENV_TEST_BAD_INT", "  ");
    assert_eq!(resolve(&r, Some(1u32)), Ok(Some(1)));
}

#[test]
fn the_sweep_refuses_a_retired_spelling_and_notices_an_ignored_row_once() {
    capture();
    static RETIRED: [Retired; 1] = [Retired {
        spelling: "NROS_ENV_TEST_OLD",
        instead: None,
    }];
    let new = EnvRow {
        retired: &RETIRED,
        ..row("NROS_ENV_TEST_NEW", None)
    };
    let ignored = EnvRow {
        disposition: Disposition::Ignore,
        help: "nano-ros writes no log file",
        ..row("NROS_ENV_TEST_IGNORED", None)
    };
    let table = [&new, &ignored];

    set("NROS_ENV_TEST_IGNORED", "/tmp");
    // On since phase-581 W14: the startup sweep notices a set IGNORE row, once
    // per process however many sessions sweep. Off, it prints nothing.
    const { assert!(SWEEP_NOTICES) };
    assert_eq!(sweep_with(&table, false), Ok(()));
    assert!(lines_with("NROS_ENV_TEST_IGNORED is set").is_empty());
    assert_eq!(sweep(&table), Ok(()));
    assert_eq!(sweep(&table), Ok(()));
    let noticed = lines_with("NROS_ENV_TEST_IGNORED is set");
    assert_eq!(noticed.len(), 1, "{noticed:?}");
    assert_eq!(noticed[0].0, nros_log::Severity::Info);
    assert_eq!(
        noticed[0].2,
        "NROS_ENV_TEST_IGNORED is set, but nano-ros does not read it: nano-ros writes no log file"
    );

    // Presence refuses, an empty value included.
    set("NROS_ENV_TEST_OLD", "");
    let want = Refusal::Retired {
        name: "NROS_ENV_TEST_OLD",
        replacement: "NROS_ENV_TEST_NEW",
        instead: None,
    };
    assert_eq!(sweep(&table), Err(want));
    assert_eq!(sweep(&table), Err(want));
    let refused = lines_with("NROS_ENV_TEST_OLD is retired");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0].2,
        "NROS_ENV_TEST_OLD is retired and no longer read; set NROS_ENV_TEST_NEW instead \
         (unset NROS_ENV_TEST_OLD)"
    );
}

/// A value the row lists as stock ROS 2's own default is not noticed; any
/// other value is, once.
#[test]
fn an_ignored_rows_stock_default_value_is_silent() {
    capture();
    let quiet = EnvRow {
        disposition: Disposition::Ignore,
        help: "scope is the file's",
        silent: &["0"],
        ..row("NROS_ENV_TEST_SILENT", None)
    };
    set("NROS_ENV_TEST_SILENT", "0");
    assert_eq!(sweep(&[&quiet]), Ok(()));
    assert!(lines_with("NROS_ENV_TEST_SILENT is set").is_empty());
    set("NROS_ENV_TEST_SILENT", "1");
    assert_eq!(sweep(&[&quiet]), Ok(()));
    assert_eq!(sweep(&[&quiet]), Ok(()));
    assert_eq!(lines_with("NROS_ENV_TEST_SILENT is set").len(), 1);
}

#[test]
fn a_conditioned_refuse_row_refuses_only_when_its_condition_holds() {
    capture();
    let conditioned = EnvRow {
        disposition: Disposition::Refuse,
        condition: Some("NROS_ENV_TEST_COND=true && NROS_ENV_TEST_STRATEGY=Enforce"),
        instead: Some("unset NROS_ENV_TEST_COND"),
        help: "no such feature",
        ..row("NROS_ENV_TEST_COND", None)
    };
    let plain = EnvRow {
        disposition: Disposition::Refuse,
        instead: Some("unset it"),
        ..row("NROS_ENV_TEST_REFUSE", None)
    };
    // Unset: nothing.
    assert_eq!(sweep(&[&conditioned]), Ok(()));
    // Set, condition not holding (the strategy is not Enforce): ignored, with
    // its notice, once.
    set("NROS_ENV_TEST_COND", "true");
    set("NROS_ENV_TEST_STRATEGY", "Permissive");
    assert_eq!(sweep(&[&conditioned]), Ok(()));
    assert_eq!(sweep(&[&conditioned]), Ok(()));
    let noticed = lines_with("NROS_ENV_TEST_COND is set, but");
    assert_eq!(noticed.len(), 1, "{noticed:?}");
    // Every clause is exact: `false` with Enforce does not enforce.
    set("NROS_ENV_TEST_COND", "false");
    set("NROS_ENV_TEST_STRATEGY", "Enforce");
    assert_eq!(sweep(&[&conditioned]), Ok(()));
    // Both clauses hold: refused, naming the row and what to do instead.
    set("NROS_ENV_TEST_COND", "true");
    let r = sweep(&[&conditioned]).unwrap_err();
    assert_eq!(
        r.to_string(),
        "NROS_ENV_TEST_COND is set, and nano-ros refuses to start with it: unset NROS_ENV_TEST_COND"
    );
    assert_eq!(lines_with("NROS_ENV_TEST_COND is set, and").len(), 1);
    set("NROS_ENV_TEST_REFUSE", "1");
    let r = sweep(&[&plain, &conditioned]).unwrap_err();
    assert_eq!(
        r.to_string(),
        "NROS_ENV_TEST_REFUSE is set, and nano-ros refuses to start with it: unset it"
    );
    // A clause without `=` never holds.
    assert!(!condition_holds("NROS_ENV_TEST_COND"));
}

/// `RMW_IMPLEMENTATION` is noticed only when it names a backend other than
/// the image's; a library naming the image's own backend stays silent.
/// (Invented backend names: a core crate names no real backend.)
#[test]
fn rmw_implementation_is_noticed_only_for_another_backend() {
    capture();
    assert!(rmw_library_names("rmw_acme_cpp", "acme"));
    assert!(rmw_library_names("rmw_microacmedds", "acme"));
    assert!(!rmw_library_names("rmw_other_cpp", "acme"));
    assert!(!rmw_library_names("rmw_acme_cpp", ""));
    // The process-wide row; no other test sets it.
    set("RMW_IMPLEMENTATION", "rmw_acme_cpp");
    assert!(!notice_rmw_implementation(Some("acme")));
    assert!(lines_with("RMW_IMPLEMENTATION=").is_empty());
    set("RMW_IMPLEMENTATION", "rmw_other_cpp");
    assert!(notice_rmw_implementation(Some("acme")));
    assert!(!notice_rmw_implementation(Some("acme")));
    let noticed = lines_with("RMW_IMPLEMENTATION=");
    assert_eq!(noticed.len(), 1, "{noticed:?}");
    assert!(
        noticed[0].2.starts_with(
            "RMW_IMPLEMENTATION=rmw_other_cpp is set, but nano-ros does not read it: \
             this image's backend is acme"
        ),
        "{noticed:?}"
    );
}

/// The C ABI agrees with the Rust calls and shares their once-bits by name.
#[test]
fn the_c_abi_reads_resolves_and_warns_once_by_name() {
    capture();
    set("NROS_ENV_TEST_C", "9");
    unsafe {
        let v = nros_env_get(c"NROS_ENV_TEST_C".as_ptr());
        assert_eq!(CStr::from_ptr(v).to_str(), Ok("9"));
        assert!(nros_env_get(c"NROS_ENV_TEST_C_UNSET".as_ptr()).is_null());
        let mut out = 0u32;
        assert_eq!(
            nros_env_resolve_u32(c"NROS_ENV_TEST_C".as_ptr(), 3, 1, &mut out),
            1
        );
        assert_eq!(out, 9);
        assert_eq!(
            nros_env_resolve_u32(c"NROS_ENV_TEST_C".as_ptr(), 3, 1, &mut out),
            1
        );
        assert_eq!(
            nros_env_resolve_u32(c"NROS_ENV_TEST_C_UNSET".as_ptr(), 0, 0, &mut out),
            0
        );
        let s = nros_env_resolve_str(c"NROS_ENV_TEST_C_UNSET".as_ptr(), c"x".as_ptr());
        assert_eq!(CStr::from_ptr(s).to_str(), Ok("x"));
        set("NROS_ENV_TEST_C_OLD", "1");
        assert_eq!(
            nros_env_refuse_retired(c"NROS_ENV_TEST_C_OLD".as_ptr(), c"NROS_ENV_TEST_C".as_ptr()),
            1
        );
        assert_eq!(
            nros_env_refuse_retired(
                c"NROS_ENV_TEST_C_GONE".as_ptr(),
                c"NROS_ENV_TEST_C".as_ptr()
            ),
            0
        );
    }
    assert_eq!(lines_with("NROS_ENV_TEST_C=9 overrides").len(), 1);
    assert_eq!(lines_with("NROS_ENV_TEST_C_OLD is retired").len(), 1);
}

/// The generated core table: the identity rows, with their statement keys and
/// the locator's retired spelling.
#[test]
fn the_core_table_holds_the_identity_rows() {
    for name in [
        "ROS_DOMAIN_ID",
        "NROS_LOCATOR",
        "NROS_SESSION_MODE",
        "NROS_RMW",
    ] {
        assert!(core_row(name).is_some(), "{name}");
    }
    assert_eq!(ROS_DOMAIN_ID.stated, Some("domain_id"));
    assert_eq!(NROS_LOCATOR.retired.len(), 1);
    assert!(
        CORE_ROWS.iter().all(|r| !r.name.contains('<')),
        "a patterned row is not a variable getenv can read"
    );
}

/// A patterned row (`NROS_BRIDGE_<N>_DOMAIN`): each filled-in variable is
/// resolved against its own statement and warns once, naming where the
/// statement lives; a malformed value is the caller's to name.
#[test]
fn a_patterned_row_resolves_per_instance_and_warns_once() {
    capture();
    set("NROS_ENV_TEST_PAT_S1_DOMAIN", "7");
    for _ in 0..2 {
        assert_eq!(
            resolve_named_from(
                "NROS_ENV_TEST_PAT_S1_DOMAIN",
                Some(3u32),
                "[[domain]] s1",
                "id"
            ),
            Ok(Some(7))
        );
    }
    assert_eq!(
        lines_with("NROS_ENV_TEST_PAT_S1_DOMAIN=7 overrides [[domain]] s1's id=3").len(),
        1
    );
    assert_eq!(
        resolve_named_from(
            "NROS_ENV_TEST_PAT_S2_DOMAIN",
            Some(3u32),
            "[[domain]] s2",
            "id"
        ),
        Ok(Some(3))
    );
    set("NROS_ENV_TEST_PAT_S3_DOMAIN", "x");
    assert_eq!(
        resolve_named_from::<u32>("NROS_ENV_TEST_PAT_S3_DOMAIN", None, "[[domain]] s3", "id"),
        Err(())
    );
}

/// `warn_once` prints the row's own words once per process.
#[test]
fn warn_once_prints_once_per_row() {
    capture();
    let r = row("NROS_ENV_TEST_WARN_ONCE", None);
    assert!(warn_once(
        &r,
        format_args!("NROS_ENV_TEST_WARN_ONCE composes")
    ));
    assert!(!warn_once(
        &r,
        format_args!("NROS_ENV_TEST_WARN_ONCE composes")
    ));
    assert_eq!(lines_with("NROS_ENV_TEST_WARN_ONCE composes").len(), 1);
}

/// A keyed warning has its own bit: it prints once, and does not consume the
/// row's.
#[test]
fn a_keyed_warning_is_once_and_separate_from_the_rows() {
    capture();
    let r = row("NROS_ENV_TEST_KEYED", None);
    assert!(warn_once_keyed(
        "NROS_ENV_TEST_KEYED:mode",
        format_args!("keyed line A")
    ));
    assert!(!warn_once_keyed(
        "NROS_ENV_TEST_KEYED:mode",
        format_args!("keyed line A")
    ));
    assert!(warn_once(&r, format_args!("row line B")));
    assert_eq!(lines_with("keyed line A").len(), 1);
    assert_eq!(lines_with("row line B").len(), 1);
}

/// `NROS_ENTRY_SPIN_MS`'s one reader: `forever`, a bounded number, and every
/// other value (unset, empty, 0, not a number) unbounded; the C funnel's
/// answer saturates rather than wrapping. The only test that sets it.
#[test]
fn the_entry_spin_has_one_reading() {
    for (value, want) in [
        ("", EntrySpin::Unbounded),
        ("0", EntrySpin::Unbounded),
        ("abc", EntrySpin::Unbounded),
        ("10ms", EntrySpin::Unbounded),
        ("forever", EntrySpin::Forever),
        (" 250 ", EntrySpin::Bounded(250)),
        ("5000000000", EntrySpin::Bounded(5_000_000_000)),
    ] {
        set("NROS_ENTRY_SPIN_MS", value);
        assert_eq!(entry_spin(), want, "{value:?}");
    }
    assert_eq!(nros_env_entry_spin_ms(), u32::MAX);
    set("NROS_ENTRY_SPIN_MS", "forever");
    assert_eq!((entry_spin_ms(), nros_env_entry_spin_ms()), (None, 0));
    set("NROS_ENTRY_SPIN_MS", "40");
    assert_eq!((entry_spin_ms(), nros_env_entry_spin_ms()), (Some(40), 40));
    // SAFETY: this test owns the variable.
    unsafe { std::env::remove_var("NROS_ENTRY_SPIN_MS") };
    assert_eq!(entry_spin(), EntrySpin::Unbounded);
    assert_eq!(entry_spin_step_ms(), 10);
    set("NROS_ENTRY_SPIN_STEP_MS", "3");
    set("NROS_ENTRY_EXPECT_MESSAGE_CALLBACKS", "x");
    assert_eq!(
        (entry_spin_step_ms(), entry_expect_message_callbacks()),
        (3, 0)
    );
}

/// A path row reads an empty value as unset; a switch is on when set at all.
#[test]
fn a_path_is_unset_when_empty_and_a_switch_when_present() {
    let p = row("NROS_ENV_TEST_PATH", None);
    assert_eq!(path(&p), None);
    set("NROS_ENV_TEST_PATH", "");
    assert_eq!(path(&p), None);
    assert!(is_on(&p));
    set("NROS_ENV_TEST_PATH", "/tmp/x");
    assert_eq!(path(&p), Some("/tmp/x"));
}

/// The C ABI's warning, once per key, on logger `nros.env`.
#[test]
fn the_c_warning_is_once_per_key() {
    capture();
    unsafe {
        assert_eq!(
            nros_env_warn_once(c"NROS_ENV_TEST_CW".as_ptr(), c"cw composes".as_ptr()),
            1
        );
        assert_eq!(
            nros_env_warn_once(c"NROS_ENV_TEST_CW".as_ptr(), c"cw composes".as_ptr()),
            0
        );
    }
    let got = lines_with("cw composes");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, "nros.env");
}
