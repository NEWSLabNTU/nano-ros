//! Issue 2714 — a `linux` image's connect facts: the domain and locator its
//! `system.toml` states are the BAKED rung, below `$ROS_DOMAIN_ID` /
//! `$NROS_LOCATOR`, on every road; and the environment overriding a stated
//! value warns at boot, naming both (user ruling).
//!
//! One fixture workspace (`fixtures/connect_facts_ws`), one bringup per
//! language, each with a `stated` image (its own `domain_id` and a `locator`)
//! and an `unstated` one, which states nothing of its own: it inherits
//! `[system] domain_id = 0` (a REQUIRED key, so a domain is always stated, and
//! a stated 0 must not read as "not stated") and no locator. The images run
//! under environments that are unset, equal to the statement, and differing. The boot line
//! (`nros::env::report`) names each field's value AND the rung it came from,
//! so the test compares the precedence, not only the value, and it compares
//! the three languages with each other, so the roads cannot drift apart.
//!
//! No router: the stated locator is a closed port, and every line read here
//! is printed before the session opens.
//!
//! Phase-581 W12 (RFC-0140 D9, issue 2739) adds the identity rows on a third
//! image per language, `<lang>_identity`: `$NROS_RMW` and `$NROS_SESSION_MODE`
//! read without a router, `$NROS_NODE_NAME` and `$NROS_NODE_NAMESPACE` against
//! one, through the graph (`ros2 node list`).

use std::{process::Command, time::Duration};

use nros_tests::{
    fixtures::{self, RequireFixture},
    output,
    process::ManagedProcess,
    project_root,
};

const WS: &str = "packages/testing/nros-tests/fixtures/connect_facts_ws";

/// A domain and locator no statement uses.
const OTHER_DOMAIN: u32 = 5;
const OTHER_LOCATOR: &str = "tcp/127.0.0.1:19";

/// What one run printed, reduced to what the ruling is about.
#[derive(Debug, PartialEq, Eq, Clone)]
struct Boot {
    domain: String,
    domain_source: String,
    locator: String,
    locator_source: String,
    domain_warning: Option<String>,
    locator_warning: Option<String>,
}

/// What `<lang>_bringup` states, read from the file so the test cannot pass
/// against a fixture that changed under it.
struct Statement {
    /// `stated`'s own domain and locator.
    stated: (u32, String),
    /// `[system] domain_id`, which `unstated` inherits.
    system_domain: u32,
}

fn statement(lang: &str) -> Statement {
    let path = project_root()
        .join(WS)
        .join(format!("src/{lang}_bringup/system.toml"));
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let v: toml::Table =
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let img = &v["image"][&format!("{lang}_stated")];
    let unstated = &v["image"][&format!("{lang}_unstated")];
    assert!(
        v["system"].get("locator").is_none()
            && unstated.get("domain_id").is_none()
            && unstated.get("locator").is_none(),
        "the premise: `unstated` states nothing of its own, and nothing states its locator"
    );
    let system_domain = u32::try_from(
        v["system"]["domain_id"]
            .as_integer()
            .expect("[system] domain_id"),
    )
    .unwrap();
    assert_eq!(
        system_domain, 0,
        "the premise: `unstated` inherits a stated 0"
    );
    let domain = u32::try_from(img["domain_id"].as_integer().expect("a domain")).unwrap();
    assert_ne!(domain, system_domain);
    assert_ne!(domain, OTHER_DOMAIN);
    let locator = img["locator"].as_str().expect("a locator").to_string();
    assert_ne!(locator, OTHER_LOCATOR);
    Statement {
        stated: (domain, locator),
        system_domain,
    }
}

fn binary(lang: &str, image: &str) -> std::path::PathBuf {
    let row = format!("workspace-connect-facts-{lang}-{image}");
    // Image ids are per bringup (`<lang>_<image>`): ids shared across
    // bringups would generate into one entry dir (issue 1582).
    let entry = format!("{lang}_{image}_entry");
    match lang {
        "rust" => fixtures::build_workspace_rust_generated_entry(&row, &entry),
        _ => fixtures::build_workspace_cmake_generated_entry(&row, &entry),
    }
    .require(&format!("prebuilt connect_facts_ws {lang} {image}"))
}

/// Boot `bin` under `env` (`None` removes the variable) and read its lines.
fn boot(bin: &std::path::Path, domain: Option<String>, locator: Option<&str>, label: &str) -> Boot {
    let mut cmd = Command::new(bin);
    match &domain {
        Some(d) => cmd.env("ROS_DOMAIN_ID", d),
        None => cmd.env_remove("ROS_DOMAIN_ID"),
    };
    match locator {
        Some(l) => cmd.env("NROS_LOCATOR", l),
        None => cmd.env_remove("NROS_LOCATOR"),
    };
    let mut p =
        ManagedProcess::spawn_image(cmd, label).unwrap_or_else(|e| panic!("spawn {label}: {e}"));
    let out = p
        .wait_for_output_pattern(output::BOOT_CONFIG_LINE, Duration::from_secs(20))
        .unwrap_or_else(|e| panic!("{label} never printed its boot config line: {e}"));
    let line = out
        .lines()
        .find(|l| l.contains(output::BOOT_CONFIG_LINE))
        .expect("the line just matched");
    // `boot config: domain <n> (<src>), locator <l> (<src>), rmw …`
    let rest =
        &line[line.find(output::BOOT_CONFIG_LINE).unwrap() + output::BOOT_CONFIG_LINE.len()..];
    let mut parts = rest.split(", ");
    let pair = |s: Option<&str>, what: &str| -> (String, String) {
        let s = s.unwrap_or_else(|| panic!("{label}: no {what} in {line:?}"));
        let s = s.strip_prefix(what).unwrap_or(s);
        let (v, src) = s
            .rsplit_once(" (")
            .unwrap_or_else(|| panic!("{label}: no source on {what} in {line:?}"));
        (v.trim().to_string(), src.trim_end_matches(')').to_string())
    };
    let (domain_v, domain_src) = pair(parts.next(), "");
    let (locator_v, locator_src) = pair(parts.next(), "locator ");
    // `<VAR>=<env> overrides system.toml's <key>=<stated>`, from the VAR on.
    let warning = |marker: &str, var: &str| {
        out.lines().find(|l| l.contains(marker)).map(|l| {
            let start = l
                .find(var)
                .unwrap_or_else(|| panic!("{label}: the warning names no `{var}`: {l:?}"));
            l[start..].trim().to_string()
        })
    };
    Boot {
        domain: domain_v,
        domain_source: domain_src,
        locator: locator_v,
        locator_source: locator_src,
        domain_warning: warning(output::ENV_OVERRIDES_DOMAIN, "ROS_DOMAIN_ID="),
        locator_warning: warning(output::ENV_OVERRIDES_LOCATOR, "NROS_LOCATOR="),
    }
}

/// What the ruling says each cell must print, for an image stating
/// `domain` and, when `Some`, `locator`: env > stated > default per field, and
/// a warning exactly where the environment sets a stated field differently.
fn expected(domain: u32, locator: Option<&str>, env: Option<(u32, &str)>) -> Boot {
    let (d, d_src) = match env {
        Some((e, _)) => (e.to_string(), "env"),
        None => (domain.to_string(), "baked"),
    };
    let (l, l_src) = match (env, locator) {
        (Some((_, e)), _) => (e.to_string(), "env"),
        (None, Some(s)) => (s.to_string(), "baked"),
        (None, None) => ("(from the backend's session config)".to_string(), "default"),
    };
    let domain_warning = env
        .filter(|(e, _)| *e != domain)
        .map(|(e, _)| format!("ROS_DOMAIN_ID={e} overrides system.toml's domain_id={domain}"));
    let locator_warning = match (env, locator) {
        (Some((_, e)), Some(s)) if e != s => Some(format!(
            "NROS_LOCATOR={e} overrides system.toml's locator={s}"
        )),
        _ => None,
    };
    Boot {
        domain: d,
        domain_source: d_src.to_string(),
        locator: l,
        locator_source: l_src.to_string(),
        domain_warning,
        locator_warning,
    }
}

#[test]
fn a_linux_image_takes_its_stated_connect_facts_below_the_environment_and_warns_when_overridden() {
    let mut per_lang: Vec<(&str, Vec<(String, Boot)>)> = Vec::new();
    for lang in ["c", "cpp", "rust"] {
        let st = statement(lang);
        let stated = binary(lang, "stated");
        let unstated = binary(lang, "unstated");
        let (sd, sl) = (st.stated.0, st.stated.1.as_str());
        let other = (OTHER_DOMAIN, OTHER_LOCATOR);
        let mut cells = Vec::new();
        for (name, bin, domain, locator, env) in [
            ("stated, env unset", &stated, sd, Some(sl), None),
            ("stated, env equal", &stated, sd, Some(sl), Some((sd, sl))),
            ("stated, env differs", &stated, sd, Some(sl), Some(other)),
            (
                "unstated, env unset",
                &unstated,
                st.system_domain,
                None,
                None,
            ),
            (
                "unstated, env set",
                &unstated,
                st.system_domain,
                None,
                Some(other),
            ),
        ] {
            let label = format!("{lang} {name}");
            let got = boot(
                bin,
                env.map(|(d, _)| d.to_string()),
                env.map(|(_, l)| l),
                &label,
            );
            assert_eq!(got, expected(domain, locator, env), "{label}");
            cells.push((name.to_string(), got));
        }
        per_lang.push((lang, cells));
    }
    // One rule on every road: the three languages print the same thing in
    // every cell (the stated values are the same in all three bringups).
    let (first, first_cells) = &per_lang[0];
    for (lang, cells) in &per_lang[1..] {
        assert_eq!(
            cells, first_cells,
            "{lang} and {first} resolve the connect facts differently"
        );
    }
}

// ---------------------------------------------------------------------------
// phase-581 W12 -- the identity rows (RFC-0140 D9, issue 2739).
//
// Each language's `<lang>_identity` image states its node's name and
// namespace (`launch/identity.launch.xml`: `<name>` under `/stated_ns`), its
// backend (`[system] rmw = "zenoh"`), its session mode (`rmw/peer.json5`:
// `mode: "peer"`, which this build cannot run, so the boot SAYS which mode it
// used, and a closed-port endpoint). Per row: unset, the stated value is used;
// set, the environment's; the warning appears exactly when both are set and
// differ, and exactly once.
// ---------------------------------------------------------------------------

/// Every variable the identity cells set or must not inherit from the shell
/// that runs the test.
const IDENTITY_VARS: [&str; 23] = [
    "ROS_DOMAIN_ID",
    "NROS_LOCATOR",
    "NROS_RMW",
    "NROS_NODE_NAME",
    "NROS_NODE_NAMESPACE",
    "NROS_SESSION_MODE",
    "ZENOH_SESSION_CONFIG_URI",
    // phase-581 W13 -- the middleware file rows and the retired six.
    "ZENOH_CONFIG_OVERRIDE",
    "CYCLONEDDS_URI",
    "ZENOH_LISTEN",
    "ZENOH_MULTICAST_SCOUTING",
    "ZENOH_SCOUTING_TIMEOUT",
    "ZENOH_TLS_ROOT_CA_CERTIFICATE",
    "ZENOH_TLS_ROOT_CA_CERTIFICATE_BASE64",
    "ZENOH_TLS_VERIFY_NAME_ON_CONNECT",
    // phase-581 W14 -- rows a sourced ROS shell carries (Humble exports
    // `ROS_LOCALHOST_ONLY=0`), each of which now prints a notice or refuses.
    "ROS_LOCALHOST_ONLY",
    "ROS_AUTOMATIC_DISCOVERY_RANGE",
    "ROS_STATIC_PEERS",
    "RMW_IMPLEMENTATION",
    "ROS_SECURITY_ENABLE",
    "ROS_SECURITY_STRATEGY",
    "RCUTILS_CONSOLE_OUTPUT_FORMAT",
    "RCUTILS_COLORIZED_OUTPUT",
];

/// The node the `<lang>_identity` launch file declares, and the namespace it
/// states, read from the file so the test cannot pass against a fixture that
/// changed under it.
fn identity_statement(lang: &str) -> (String, String) {
    let path = project_root()
        .join(WS)
        .join(format!("src/{lang}_bringup/launch/identity.launch.xml"));
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let attr = |key: &str| -> String {
        let node = text
            .find("<node ")
            .map(|i| &text[i..])
            .expect("a <node> element");
        let at = node
            .find(&format!(" {key}=\""))
            .unwrap_or_else(|| panic!("{}: no `{key}` on the node", path.display()));
        let rest = &node[at + key.len() + 3..];
        rest[..rest.find('"').expect("a closing quote")].to_string()
    };
    let rmw_file = project_root()
        .join(WS)
        .join(format!("src/{lang}_bringup/rmw/peer.json5"));
    let rmw = std::fs::read_to_string(&rmw_file).expect("the identity image's session file");
    assert!(
        rmw.contains("mode: \"peer\""),
        "the premise: the session file states peer mode"
    );
    (attr("name"), attr("namespace"))
}

/// Run `bin` with `env` (everything else in [`IDENTITY_VARS`] removed) until
/// it exits or `wait` passes, and return everything it printed.
fn identity_run(
    bin: &std::path::Path,
    env: &[(&str, &str)],
    label: &str,
    wait: Duration,
) -> String {
    let mut cmd = Command::new(bin);
    for v in IDENTITY_VARS {
        cmd.env_remove(v);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut p =
        ManagedProcess::spawn_image(cmd, label).unwrap_or_else(|e| panic!("spawn {label}: {e}"));
    // A run that prints nothing is the failure, and says why.
    match p.wait_for_all_output(wait) {
        Ok(out) => out,
        Err(e) => panic!("{label}: the image printed nothing ({e})"),
    }
}

/// How many lines of `out` carry `marker`.
fn count(out: &str, marker: &str) -> usize {
    out.lines().filter(|l| l.contains(marker)).count()
}

/// One line per run for the record `docs/roadmap/data/phase-581-w12-measure.md`
/// quotes: the resolved backend and its source, and how many times each
/// warning and the peer-mode refusal were printed.
fn record(label: &str, out: &str) {
    let (rmw, src) = boot_rmw(out, label);
    eprintln!(
        "{label}: rmw {rmw} ({src}); warnings rmw={} mode={}; peer refused={}",
        count(out, output::ENV_OVERRIDES_RMW),
        count(out, output::ENV_OVERRIDES_SESSION_MODE),
        count(out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER)
    );
}

/// The `rmw <value> (<source>)` field of the boot line.
fn boot_rmw(out: &str, label: &str) -> (String, String) {
    let line = out
        .lines()
        .find(|l| l.contains(output::BOOT_CONFIG_LINE))
        .unwrap_or_else(|| panic!("{label}: no boot config line in:\n{out}"));
    let rest = &line[line
        .find(", rmw ")
        .unwrap_or_else(|| panic!("{label}: {line}"))
        + 6..];
    let (v, src) = rest
        .rsplit_once(" (")
        .unwrap_or_else(|| panic!("{label}: no rmw source in {line:?}"));
    (v.trim().to_string(), src.trim_end_matches(')').to_string())
}

/// `NROS_RMW` and `NROS_SESSION_MODE`, without a router: the boot line names
/// the backend the image resolved and where from, and the session file's
/// `mode: "peer"` is what makes the session refuse to open (this build has no
/// multicast transport), so the refusal's presence says which mode was used.
#[test]
fn a_linux_image_takes_its_stated_rmw_and_session_mode_below_the_environment() {
    const BOOT: Duration = Duration::from_secs(10);
    for lang in ["c", "cpp", "rust"] {
        let _ = identity_statement(lang);
        let bin = binary(lang, "identity");
        let rmw_warning = |out: &str| count(out, output::ENV_OVERRIDES_RMW);
        let mode_warning = |out: &str| count(out, output::ENV_OVERRIDES_SESSION_MODE);
        let peer = |out: &str| count(out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER);

        // Env unset: the stated backend (the only one linked) and the stated
        // peer mode, and no warning.
        let label = format!("{lang} identity, env unset");
        let out = identity_run(&bin, &[], &label, BOOT);
        record(&label, &out);
        // phase-581 W15: the backend is named the same way on every road
        // (Rust used to print `(unique) (default)`, C/C++ `zenoh (baked)`).
        assert_eq!(
            boot_rmw(&out, &label),
            ("zenoh".into(), "baked".into()),
            "{label}: the boot line names the stated backend\n{out}"
        );
        assert!(
            peer(&out) >= 1,
            "{label}: the stated peer mode was not used\n{out}"
        );
        assert_eq!(
            (rmw_warning(&out), mode_warning(&out)),
            (0, 0),
            "{label}\n{out}"
        );

        // Env equal to the statement: the env's value, no warning.
        let label = format!("{lang} identity, env equal");
        let out = identity_run(
            &bin,
            &[("NROS_RMW", "zenoh"), ("NROS_SESSION_MODE", "peer")],
            &label,
            BOOT,
        );
        record(&label, &out);
        assert_eq!(
            boot_rmw(&out, &label),
            ("zenoh".into(), "env".into()),
            "{label}\n{out}"
        );
        assert!(peer(&out) >= 1, "{label}\n{out}");
        assert_eq!(
            (rmw_warning(&out), mode_warning(&out)),
            (0, 0),
            "{label}\n{out}"
        );

        // `NROS_RMW` differs: the env's backend is the one asked for (and is
        // not linked, so the session does not open), warned once.
        let label = format!("{lang} identity, NROS_RMW differs");
        let out = identity_run(&bin, &[("NROS_RMW", "xrce")], &label, BOOT);
        record(&label, &out);
        assert_eq!(
            boot_rmw(&out, &label),
            ("xrce".into(), "env".into()),
            "{label}\n{out}"
        );
        assert_eq!(rmw_warning(&out), 1, "{label}: one rmw warning\n{out}");
        assert!(
            out.contains("NROS_RMW=xrce overrides system.toml's rmw=zenoh"),
            "{label}\n{out}"
        );

        // `NROS_SESSION_MODE` differs: client wins over the file's peer, so
        // the session tries to connect (the closed port) instead of refusing
        // peer mode, warned once.
        let label = format!("{lang} identity, NROS_SESSION_MODE differs");
        let out = identity_run(&bin, &[("NROS_SESSION_MODE", "client")], &label, BOOT);
        record(&label, &out);
        assert_eq!(
            peer(&out),
            0,
            "{label}: the file's peer mode was used\n{out}"
        );
        assert_eq!(mode_warning(&out), 1, "{label}: one mode warning\n{out}");
        assert!(
            out.contains("NROS_SESSION_MODE=client overrides the session file's mode=peer"),
            "{label}\n{out}"
        );
    }
}

/// `NROS_NODE_NAME` and `NROS_NODE_NAMESPACE` (issue 2739), against a router:
/// what the graph shows is the node's name, so the run reads it with
/// `ros2 node list` (the node's liveliness token). The environment's locator
/// and client mode get the image onto the router. Each `<lang>_identity`
/// image states one node, so the name renames it (the rule
/// `nros_node::executor::env_identity` applies), and each variable warns once
/// where it differs from what the image states.
#[test]
fn a_linux_image_takes_its_launch_declared_node_identity_below_the_environment() {
    nros_tests::ros2::require_ros2();
    nros_tests::process::require_zenohd();
    let router = nros_tests::fixtures::ZenohRouter::start_unique()
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd: {e}"));
    let locator = router.locator();
    for lang in ["c", "cpp", "rust"] {
        let (name, ns) = identity_statement(lang);
        assert_eq!(ns, "/stated_ns", "the premise");
        let bin = binary(lang, "identity");
        for (case, env_name, env_ns) in [
            ("unset", None, None),
            ("equal", Some(name.as_str()), Some(ns.as_str())),
            ("differs", Some("renamed"), Some("/env_ns")),
        ] {
            let label = format!("{lang} identity, node identity {case}");
            let mut cmd = Command::new(&bin);
            for v in IDENTITY_VARS {
                cmd.env_remove(v);
            }
            cmd.env("NROS_LOCATOR", &locator)
                .env("NROS_SESSION_MODE", "client");
            if let Some(n) = env_name {
                cmd.env("NROS_NODE_NAME", n);
            }
            if let Some(n) = env_ns {
                cmd.env("NROS_NODE_NAMESPACE", n);
            }
            let want = format!("{}/{}", env_ns.unwrap_or(&ns), env_name.unwrap_or(&name));
            let mut p = ManagedProcess::spawn_image(cmd, &label)
                .unwrap_or_else(|e| panic!("spawn {label}: {e}"));
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut listing = String::new();
            while std::time::Instant::now() < deadline {
                listing = nros_tests::ros2::ros2_node_list(
                    &locator,
                    nros_tests::ros2::DEFAULT_ROS_DISTRO,
                )
                .unwrap_or_default();
                if listing.lines().any(|l| l.trim() == want) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            let out = match p.wait_for_all_output(Duration::from_secs(1)) {
                Ok(out) => out,
                Err(e) => panic!("{label}: the image printed nothing ({e})"),
            };
            let nodes: Vec<&str> = listing
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with('/'))
                .collect();
            assert!(
                nodes.contains(&want.as_str()),
                "{label}: the graph must show {want}; it shows {nodes:?}\n{out}"
            );
            if case == "differs" {
                let stated = format!("{ns}/{name}");
                assert!(
                    !nodes.contains(&stated.as_str()),
                    "{label}: the node is still on the graph as {stated}: {nodes:?}"
                );
            }
            let (n_warn, ns_warn) = (
                count(&out, output::ENV_RENAMES_ONLY_NODE),
                count(&out, output::ENV_OVERRIDES_NODE_NAMESPACE),
            );
            // The record `docs/roadmap/data/phase-581-w12-measure.md` quotes.
            eprintln!(
                "{label}: graph {nodes:?}; warnings name={n_warn} namespace={ns_warn} mode={}",
                count(&out, output::ENV_OVERRIDES_SESSION_MODE)
            );
            let warned = usize::from(case == "differs");
            assert_eq!((n_warn, ns_warn), (warned, warned), "{label}\n{out}");
            if case == "differs" {
                assert!(
                    out.contains(&format!(
                        "NROS_NODE_NAME=renamed renames node `{name}`, the image's only node"
                    )) && out.contains(
                        "NROS_NODE_NAMESPACE=/env_ns overrides node `renamed`'s namespace `/stated_ns`"
                    ),
                    "{label}\n{out}"
                );
            }
            // The client mode that puts it on the router overrides the file's
            // peer, warned once however many sessions or nodes resolve it.
            assert_eq!(
                count(&out, output::ENV_OVERRIDES_SESSION_MODE),
                1,
                "{label}\n{out}"
            );
        }
    }
    drop(router);
}

// ---------------------------------------------------------------------------
// phase-581 W13 -- the middleware files and the `ZENOH_*` retirement
// (RFC-0140 D9, Decision 4).
//
// The `<lang>_identity` images bake a session file (`rmw/peer.json5`: `mode:
// "peer"`, which this build refuses, and a closed-port endpoint); the
// `<lang>_unstated` images bake none. So the peer-mode refusal says whether
// the baked file still decided the session, and an unstated image is the
// image with no file to warn about.
// ---------------------------------------------------------------------------

/// The six `ZENOH_*` variables nano-ros invented and what each must name,
/// read from the zenoh package's `nros-knobs.toml` (the row that replaced
/// them), so the test cannot pass against a table that changed under it.
fn retired_zenoh_variables() -> Vec<(String, String)> {
    let path = project_root().join("packages/rmw/zenoh/nros-rmw-zenoh/nros-knobs.toml");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let v: toml::Table =
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let row = v["env"]
        .as_array()
        .expect("[[env]] rows")
        .iter()
        .find(|r| r.get("name").and_then(|n| n.as_str()) == Some("ZENOH_CONFIG_OVERRIDE"))
        .expect("the ZENOH_CONFIG_OVERRIDE row");
    let out: Vec<(String, String)> = row["retired"]
        .as_array()
        .expect("its retired spellings")
        .iter()
        .map(|r| {
            let spelling = r["spelling"].as_str().expect("a spelling");
            (
                spelling
                    .strip_prefix("run:")
                    .expect("a run: spelling")
                    .to_string(),
                r["instead"].as_str().expect("an instead").to_string(),
            )
        })
        .collect();
    assert_eq!(out.len(), 6, "the premise: the six of Decision 4");
    assert!(
        out.iter()
            .all(|(_, i)| i.starts_with("ZENOH_CONFIG_OVERRIDE='")),
        "each names a ZENOH_CONFIG_OVERRIDE key: {out:?}"
    );
    out
}

/// Each of the six refuses the boot, naming its `ZENOH_CONFIG_OVERRIDE` key,
/// once, and before the session file is looked at (no peer-mode refusal).
#[test]
fn a_linux_image_refuses_each_retired_zenoh_variable_naming_its_override_key() {
    const BOOT: Duration = Duration::from_secs(10);
    let six = retired_zenoh_variables();
    for lang in ["c", "cpp", "rust"] {
        let bin = binary(lang, "identity");
        for (var, instead) in &six {
            let label = format!("{lang} identity, {var} set");
            let out = identity_run(&bin, &[(var.as_str(), "1")], &label, BOOT);
            let want = format!("{var}{}{instead}", output::ENV_RETIRED_USE);
            let refused = count(&out, &want);
            let peer = count(&out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER);
            // The record `docs/roadmap/data/phase-581-w13-measure.md` quotes.
            eprintln!("{label}: refused={refused} peer refused={peer}");
            assert_eq!(refused, 1, "{label}: want {want:?} once\n{out}");
            assert_eq!(
                peer, 0,
                "{label}: the session went on to the file's mode\n{out}"
            );
        }
    }
}

/// A file row warns once when the image baked a file, and not when it did
/// not; each acts (the baked peer mode no longer decides the session).
#[test]
fn a_linux_image_warns_once_when_a_zenoh_file_variable_meets_its_baked_file() {
    const BOOT: Duration = Duration::from_secs(10);
    let dir = tempfile::tempdir().expect("tempdir");
    // A client session to the closed port (TCP 9): it prints its boot lines
    // and fails to connect, with no router to start or race.
    let file = dir.path().join("client.json5");
    std::fs::write(
        &file,
        "{ mode: \"client\", connect: { endpoints: [\"tcp/127.0.0.1:9\"] } }\n",
    )
    .unwrap();
    let file = file.to_str().unwrap().to_string();
    for lang in ["c", "cpp", "rust"] {
        let identity = binary(lang, "identity");
        let unstated = binary(lang, "unstated");
        let peer = |out: &str| count(out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER);
        let uri_warning = |out: &str| count(out, output::ZENOH_URI_REPLACES_BAKED_FILE);
        let ovr_warning = |out: &str| count(out, output::ZENOH_OVERRIDE_CHANGES_BAKED_FILE);
        type Case<'a> = (
            &'a str,
            &'a std::path::Path,
            Vec<(&'a str, &'a str)>,
            (usize, usize),
            bool,
        );
        // (case, image, env, (uri warnings, override warnings), file's peer mode used)
        let cases: Vec<Case> = vec![
            (
                "URI over a baked file",
                identity.as_path(),
                vec![("ZENOH_SESSION_CONFIG_URI", file.as_str())],
                (1, 0),
                false,
            ),
            (
                "URI, no baked file",
                unstated.as_path(),
                vec![("ZENOH_SESSION_CONFIG_URI", file.as_str())],
                (0, 0),
                false,
            ),
            (
                "override of a baked key",
                identity.as_path(),
                vec![("ZENOH_CONFIG_OVERRIDE", "mode=\"client\"")],
                (0, 1),
                false,
            ),
            (
                "override of an unbaked key",
                identity.as_path(),
                vec![("ZENOH_CONFIG_OVERRIDE", "scouting/timeout=1000")],
                (0, 0),
                true,
            ),
            (
                "override, no baked file",
                unstated.as_path(),
                vec![(
                    "ZENOH_CONFIG_OVERRIDE",
                    "connect/endpoints=[\"tcp/127.0.0.1:9\"]",
                )],
                (0, 0),
                false,
            ),
            // Over a URI file, the override changes nothing the image stated.
            (
                "override over the URI file",
                identity.as_path(),
                vec![
                    ("ZENOH_SESSION_CONFIG_URI", file.as_str()),
                    ("ZENOH_CONFIG_OVERRIDE", "mode=\"client\""),
                ],
                (1, 0),
                false,
            ),
        ];
        for (case, bin, env, warnings, file_peer) in cases {
            let label = format!("{lang} {case}");
            let out = identity_run(bin, &env, &label, BOOT);
            let got = (uri_warning(&out), ovr_warning(&out));
            eprintln!(
                "{label}: warnings uri={} override={}; peer refused={}",
                got.0,
                got.1,
                peer(&out)
            );
            assert_eq!(got, warnings, "{label}\n{out}");
            assert_eq!(peer(&out) >= 1, file_peer, "{label}: peer mode\n{out}");
            if case == "override of a baked key" {
                assert!(
                    out.contains(&format!(
                        "{}mode=peer",
                        output::ZENOH_OVERRIDE_CHANGES_BAKED_FILE
                    )),
                    "{label}: the warning names the file's key and value\n{out}"
                );
            }
        }
    }
}

/// `ZENOH_CONFIG_OVERRIDE` acts on every road (W0's method: the override is
/// what opens the session): with no `NROS_LOCATOR`, the identity image's
/// baked file (peer mode, a closed port) cannot open a session; the override
/// sets client mode and the router's endpoint, and the node reaches the
/// graph. It warns once, naming the file's keys it changed.
#[test]
fn a_linux_image_acts_on_zenoh_config_override() {
    nros_tests::ros2::require_ros2();
    nros_tests::process::require_zenohd();
    let router = nros_tests::fixtures::ZenohRouter::start_unique()
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd: {e}"));
    let locator = router.locator();
    let over = format!("mode=\"client\";connect/endpoints=[\"{locator}\"]");
    for lang in ["c", "cpp", "rust"] {
        let (name, ns) = identity_statement(lang);
        let want = format!("{ns}/{name}");
        let bin = binary(lang, "identity");
        let label = format!("{lang} identity, ZENOH_CONFIG_OVERRIDE to the router");
        let mut cmd = Command::new(&bin);
        for v in IDENTITY_VARS {
            cmd.env_remove(v);
        }
        cmd.env("ZENOH_CONFIG_OVERRIDE", &over);
        let mut p = ManagedProcess::spawn_image(cmd, &label)
            .unwrap_or_else(|e| panic!("spawn {label}: {e}"));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut listing = String::new();
        while std::time::Instant::now() < deadline {
            listing =
                nros_tests::ros2::ros2_node_list(&locator, nros_tests::ros2::DEFAULT_ROS_DISTRO)
                    .unwrap_or_default();
            if listing.lines().any(|l| l.trim() == want) {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let out = match p.wait_for_all_output(Duration::from_secs(1)) {
            Ok(out) => out,
            Err(e) => panic!("{label}: the image printed nothing ({e})"),
        };
        let nodes: Vec<&str> = listing
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with('/'))
            .collect();
        let warned = count(&out, output::ZENOH_OVERRIDE_CHANGES_BAKED_FILE);
        // The record `docs/roadmap/data/phase-581-w13-measure.md` quotes.
        eprintln!(
            "{label}: graph {nodes:?}; override warnings={warned}; peer refused={}",
            count(&out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER)
        );
        assert!(
            nodes.contains(&want.as_str()),
            "{label}: the graph must show {want}; it shows {nodes:?}\n{out}"
        );
        assert_eq!(warned, 1, "{label}\n{out}");
        assert!(
            out.contains("mode=peer") && out.contains("connect=tcp/127.0.0.1:9"),
            "{label}: the warning names the file's mode and endpoint\n{out}"
        );
    }
    drop(router);
}

/// `CYCLONEDDS_URI` is compared and reported only: on an image that baked a
/// Cyclone file (`examples/workspaces/cpp`'s `demo_bringup` ships
/// `rmw/cyclonedds.xml`) it warns once that the two COMPOSE; on one that baked
/// none (`examples/workspaces/rust`'s `demo_bringup` ships no `rmw/`), Cyclone
/// reads it alone and nothing is said.
#[test]
fn a_cyclone_image_says_cyclonedds_uri_composes_with_its_baked_file() {
    const RUN: Duration = Duration::from_secs(8);
    let baked_file =
        project_root().join("examples/workspaces/cpp/src/demo_bringup/rmw/cyclonedds.xml");
    assert!(
        baked_file.is_file(),
        "the premise: {} is baked",
        baked_file.display()
    );
    assert!(
        !project_root()
            .join("examples/workspaces/rust/src/demo_bringup/rmw")
            .exists(),
        "the premise: the rust demo_bringup bakes no middleware file"
    );
    let baked = fixtures::build_workspace_cmake_generated_entry(
        "workspace-cpp-native-cyclonedds",
        "linux_cyclonedds_entry",
    )
    .require("prebuilt examples/workspaces/cpp linux_cyclonedds");
    let unbaked = fixtures::build_native_workspace_rust_cyclonedds_entry()
        .require("prebuilt examples/workspaces/rust linux_cyclonedds")
        .to_path_buf();
    let uri = "<CycloneDDS><Domain><General><AllowMulticast>default</AllowMulticast>\
               </General></Domain></CycloneDDS>";
    for (label, bin, want) in [
        ("cpp cyclone, baked file", baked.as_path(), 1),
        ("rust cyclone, no baked file", unbaked.as_path(), 0),
    ] {
        let mut cmd = Command::new(bin);
        for v in IDENTITY_VARS {
            cmd.env_remove(v);
        }
        // The baked `cyclonedds.xml` enables tracing (`<Verbosity>warning`),
        // and on a hosted image Cyclone then opens its default
        // `<OutputFile>`, `cyclonedds.log`, in the working directory: run
        // the image in a temporary one, never in the source tree.
        let cwd = tempfile::tempdir().expect("tempdir");
        cmd.current_dir(cwd.path());
        cmd.env(
            "ROS_DOMAIN_ID",
            nros_tests::unique_ros_domain_id().to_string(),
        );
        // Issue 1009: the loopback pin is itself a `CYCLONEDDS_URI` (a
        // profile file); with the pin opted out, a document of our own.
        nros_tests::dds_isolation::apply_to_command(&mut cmd);
        if !cmd
            .get_envs()
            .any(|(k, v)| k == "CYCLONEDDS_URI" && v.is_some())
        {
            cmd.env("CYCLONEDDS_URI", uri);
        }
        let mut p = ManagedProcess::spawn_image(cmd, label)
            .unwrap_or_else(|e| panic!("spawn {label}: {e}"));
        let out = match p.wait_for_all_output(RUN) {
            Ok(out) => out,
            Err(e) => panic!("{label}: the image printed nothing ({e})"),
        };
        let warned = count(&out, output::CYCLONEDDS_URI_COMPOSES);
        // The record `docs/roadmap/data/phase-581-w13-measure.md` quotes.
        eprintln!("{label}: compose warnings={warned}");
        assert_eq!(warned, want, "{label}\n{out}");
        if want == 1 {
            assert!(
                out.contains("Cyclone applies both"),
                "{label}: the warning says the two compose\n{out}"
            );
            // phase-581 W15: the backend's line moved behind <nros/env.h>,
            // onto the logger every `nros-env` line is logged on.
            let line = out
                .lines()
                .find(|l| l.contains(output::CYCLONEDDS_URI_COMPOSES))
                .expect("counted above");
            assert!(
                line.contains(output::ENV_LOGGER),
                "{label}: the compose warning is on logger {}: {line}",
                output::ENV_LOGGER
            );
        }
    }
}

/// Ruled 2026-11-21: a `ZENOH_CONFIG_OVERRIDE` `mode` wins over
/// `NROS_SESSION_MODE` (rmw_zenoh applies the override last), and when both
/// are set and disagree the process warns once naming both. The peer-mode
/// refusal says which mode the session used.
#[test]
fn a_zenoh_config_override_mode_wins_over_nros_session_mode() {
    const BOOT: Duration = Duration::from_secs(10);
    for lang in ["c", "cpp", "rust"] {
        let bin = binary(lang, "identity");
        for (session_mode, over, warned, peer_used) in [
            ("client", "mode=\"peer\"", 1, true),
            ("peer", "mode=\"client\"", 1, false),
            ("client", "mode=\"client\"", 0, false),
        ] {
            let label =
                format!("{lang} NROS_SESSION_MODE={session_mode} ZENOH_CONFIG_OVERRIDE={over}");
            let out = identity_run(
                &bin,
                &[
                    ("NROS_SESSION_MODE", session_mode),
                    ("ZENOH_CONFIG_OVERRIDE", over),
                ],
                &label,
                BOOT,
            );
            let w = count(&out, output::ZENOH_OVERRIDE_MODE_OVER_SESSION_MODE);
            let peer = count(&out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER);
            // The record `docs/roadmap/data/phase-581-w13-measure.md` quotes.
            eprintln!("{label}: mode warnings={w}; peer refused={peer}");
            assert_eq!(w, warned, "{label}\n{out}");
            assert_eq!(
                peer >= 1,
                peer_used,
                "{label}: the override's mode was not used\n{out}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Phase-581 W14 (RFC-0140 D9) -- the IGNORE and REFUSE rows on every road. The
// two-session count and every row are `tests/host_env_notices.rs` (one C
// image); here each language's identity image answers the questions whose
// code differs by road: the startup sweep's notice (`ROS_LOCALHOST_ONLY=1`,
// and the silence of a sourced Humble shell's `0`), `RMW_IMPLEMENTATION` against the image's
// backend (the Rust road resolves a UNIQUE backend, the C and C++ roads a
// baked one), and the enforced-security refusal.
// ---------------------------------------------------------------------------

/// One every-road case: its label, the environment it sets, the line it
/// looks for, and how many times.
type RoadCase<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a str, usize);

#[test]
fn a_linux_image_notices_ignored_variables_and_refuses_enforced_security_on_every_road() {
    const BOOT: Duration = Duration::from_secs(10);
    let localhost = format!(
        "ROS_LOCALHOST_ONLY{}Discovery scope is the middleware file's (rmw_config).",
        output::ENV_NOT_READ
    );
    let rmw_other = format!(
        "RMW_IMPLEMENTATION=rmw_cyclonedds_cpp{}zenoh",
        output::ENV_RMW_IMPLEMENTATION_NOT_READ
    );
    let refused = format!(
        "ROS_SECURITY_ENABLE{}nano-ros has no SROS2 support; unset ROS_SECURITY_ENABLE or \
         ROS_SECURITY_STRATEGY",
        output::ENV_REFUSED
    );
    for lang in ["c", "cpp", "rust"] {
        let bin = binary(lang, "identity");
        let cases: [RoadCase<'_>; 5] = [
            // A sourced Humble shell's value: stock ROS 2's own default, so
            // it changes nothing there either and is not noticed.
            (
                "ROS_LOCALHOST_ONLY=0",
                vec![("ROS_LOCALHOST_ONLY", "0")],
                output::ENV_NOT_READ,
                0,
            ),
            (
                "ROS_LOCALHOST_ONLY=1",
                vec![("ROS_LOCALHOST_ONLY", "1")],
                &localhost,
                1,
            ),
            (
                "RMW_IMPLEMENTATION=rmw_zenoh_cpp",
                vec![("RMW_IMPLEMENTATION", "rmw_zenoh_cpp")],
                output::ENV_NOT_READ,
                0,
            ),
            (
                "RMW_IMPLEMENTATION=rmw_cyclonedds_cpp",
                vec![("RMW_IMPLEMENTATION", "rmw_cyclonedds_cpp")],
                &rmw_other,
                1,
            ),
            (
                "enforced security",
                vec![
                    ("ROS_SECURITY_ENABLE", "true"),
                    ("ROS_SECURITY_STRATEGY", "Enforce"),
                ],
                &refused,
                1,
            ),
        ];
        for (case, env, marker, want) in cases {
            let label = format!("{lang} identity, {case}");
            let out = identity_run(&bin, &env, &label, BOOT);
            // The log line, logger `nros.env`. (The Rust road also panics
            // with the same reason, `resolve_hosted`; that line is not
            // the log's and is not counted.)
            let got = out
                .lines()
                .filter(|l| l.contains(marker) && l.contains(output::ENV_LOGGER))
                .count();
            let peer = count(&out, output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER);
            // The record docs/roadmap/data/phase-581-w14-measure.md quotes.
            eprintln!("{label}: lines={got} peer refused={peer}");
            assert_eq!(got, want, "{label}: want {marker:?} x{want}\n{out}");
            if case == "enforced security" {
                // Refused at the resolve, before the session file is read.
                assert_eq!(peer, 0, "{label}: the boot went on\n{out}");
            } else {
                // An ignored variable stops nothing: the boot reaches the
                // session file's (refused) peer mode.
                assert!(peer >= 1, "{label}: the boot stopped\n{out}");
                assert_eq!(
                    count(&out, output::ENV_NOT_READ),
                    want,
                    "{label}: no other notice\n{out}"
                );
            }
        }

        // RFC-0140 Decision 5 on this road: rcutils' console format shapes
        // the notice line itself (the Linux console sink, C, C++ and Rust).
        let label = format!("{lang} identity, RCUTILS_CONSOLE_OUTPUT_FORMAT");
        let out = identity_run(
            &bin,
            &[
                ("ROS_LOCALHOST_ONLY", "1"),
                (
                    "RCUTILS_CONSOLE_OUTPUT_FORMAT",
                    "<{severity}|{name}> {message}",
                ),
            ],
            &label,
            BOOT,
        );
        let want = format!("<INFO|{}> {localhost}", output::ENV_LOGGER);
        let formatted = out.lines().filter(|l| l.trim_end() == want).count();
        eprintln!("{label}: formatted lines={formatted}");
        assert_eq!(formatted, 1, "{label}: want {want:?} once\n{out}");
    }
}
