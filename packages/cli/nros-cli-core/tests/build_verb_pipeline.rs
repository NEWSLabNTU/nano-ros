//! `nros build` stages 1→2→4 compose (phase-383 W2.c).
//!
//! An integration test because the property under test is that the stages
//! COMPOSE: discovery feeds image resolution feeds board resolution feeds
//! driver choice. Both halves were unit-tested and the composition still had a
//! real defect — the driver was chosen from the board NAME rather than its
//! platform, so a Zephyr image resolved to `cargo` and would have demanded a
//! generated root a west app does not need.
//!
//! Calls `plan_builds` directly rather than spawning the binary. Two reasons,
//! and the second is the important one: a test that locates `target/*/nros`
//! finds whatever was last built there, which during this work was a binary
//! predating the verb (`unrecognized subcommand 'build'`); and a test that
//! SKIPS when the binary is absent reports PASS on the very host it was meant
//! to warn about — the vacuous-test antipattern this repository gates against.
//! `plan_builds` performs no I/O beyond reading the workspace, so there is
//! nothing to spawn.

use std::path::Path;

use nros_cli_core::{
    builder::plan::Driver,
    cmd::build::{Args, plan_builds},
};

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// A `package.xml` declaring `<depend>` on each of `depends`.
fn pkg_xml_needing(name: &str, depends: &[&str]) -> String {
    let deps: String = depends
        .iter()
        .map(|d| format!("<depend>{d}</depend>\n"))
        .collect();
    format!(
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>{name}</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n\
         {deps}</package>\n"
    )
}

fn pkg_xml(name: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>{name}</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n</package>\n"
    )
}

/// The nano-ros checkout under test — the board catalog lives there, not in
/// the fixture workspace.
fn repo_root() -> std::path::PathBuf {
    // CARGO_MANIFEST_DIR is packages/cli/nros-cli-core.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf();
    assert!(
        root.join("packages/boards").is_dir(),
        "board catalog not found under {} — the test's path arithmetic is wrong, \
         which must fail rather than silently skip",
        root.display()
    );
    root
}

/// A workspace with a node package, a cargo-only helper, and one bringup
/// declaring two images on different platforms.
fn fixture(dir: &Path) {
    write(
        &dir.join("src/talker_pkg/package.xml"),
        &pkg_xml("talker_pkg"),
    );
    // A real Rust node package carries BOTH — package.xml makes it a ROS
    // package, Cargo.toml makes it buildable. Only the second makes it a cargo
    // workspace member.
    write(
        &dir.join("src/talker_pkg/Cargo.toml"),
        "[package]\nname = \"talker_pkg\"\nversion = \"0.0.0\"\n",
    );
    write(
        &dir.join("src/demo_bringup/package.xml"),
        &pkg_xml("demo_bringup"),
    );
    write(
        &dir.join("src/demo_bringup/system.toml"),
        "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
         [image_defaults]\nrmw = \"zenoh\"\n\n\
         [image.zephyr]\nboard = \"zephyr\"\n\n\
         [image.linux]\nboard = \"linux\"\n",
    );
    // phase-383 F4 — a cargo package carrying no package.xml. Found by the walk:
    // a workspace has no root manifest to list it in (RFC-0098 D9).
    write(
        &dir.join("src/helper/Cargo.toml"),
        "[package]\nname = \"helper\"\nversion = \"0.0.0\"\n",
    );
    // Stage 3 refuses a workspace that has never been synced (issue 0463: the
    // alternative failure is a cargo manifest-PARSE error four frames deep that
    // never names `nros sync`). A real workspace has this; so must the fixture.
    std::fs::create_dir_all(dir.join("build/nros")).unwrap();
}

fn args(ws: &Path, images: &[&str]) -> Args {
    selected_args(ws, images, &[], &[])
}

/// Issue 2520 -- these tests run the planner over fixtures `nros sync` never
/// ran on, so their models cannot resolve; derivation is not their subject.
/// State the policy rather than inherit it: the `just` lanes export
/// `refuse`, a bare `cargo test` does not, and a test's verdict must not
/// depend on which one started it. Every in-process entry point here calls it.
fn pin_policy() {
    use nros_cli_core::orchestration::metadata_refresh::ProbeFailurePolicy;
    ProbeFailurePolicy::pin(ProbeFailurePolicy::Warn).expect("one policy for the test binary");
}

/// [`args`], narrowed by the phase-420 W7 selection verbs.
fn selected_args(ws: &Path, images: &[&str], select: &[&str], up_to: &[&str]) -> Args {
    pin_policy();
    Args {
        images: images.iter().map(|s| (*s).to_string()).collect(),
        workspace: Some(ws.to_path_buf()),
        nano_ros_path: Some(repo_root()),
        // These are PLAN tests: they assert what would be run, never run it,
        // so no Zephyr is resolved and none is named.
        zephyr_workspace: None,
        board: None,
        all: false,
        emit: None,
        dry_run: true,
        verbose: false,
        explain_sizing: false,
        offline: false,
        selection: nros_cli_core::cmd::build::SelectionArgs {
            packages_select: select.iter().map(|s| (*s).to_string()).collect(),
            packages_up_to: up_to.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        },
        continue_on_error: false,
        cmake_args: Vec::new(),
        cargo_args: Vec::new(),
        profile: None,
        jobs: None,
        parallel_workers: None,
        build_base: None,
        check: None,
        allow_overriding: Vec::new(),
        native_args: Vec::new(),
    }
}

#[test]
fn a_zephyr_image_resolves_to_west_and_needs_no_generated_root() {
    // The composition defect this test exists for. The board id (`zephyr`) says
    // nothing about how it is BUILT, so choosing a driver on the board NAME picked
    // cargo and demanded a root a west app does not need (RFC-0065 D3).
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");

    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].platform, "zephyr");
    assert_eq!(plans[0].driver, Driver::West);
    let hand = plans[0]
        .handoff
        .as_ref()
        .expect("west needs no generated root, so a handoff exists today");
    assert!(
        hand.display()
            .contains("west build -b native_sim/native/64"),
        "the handoff carries the FRAMEWORK board string: {}",
        hand.display()
    );
}

/// Issue 1669 — every west image gets its OWN build dir,
/// `build/<coordinate>/<bringup>__<image>_west`, in west's first argument zone.
/// West's default is `build/` under the cwd, which is the workspace root here:
/// the first Zephyr image configured into nros's own `build/` and the second
/// image of the workspace was refused. A caller's `-- -d <dir>` (the fixture
/// lanes pass one) still wins, and then no second `-d` is added.
/// Issue 2281 -- a repeat of the same `nros build` on a finished west
/// configure builds it without re-configuring: `west build` re-runs CMake
/// whenever it is handed CMake arguments, and every Zephyr re-configure
/// relinks the image. The configure records its command's digest in the CMake
/// cache; the next plan finds it and hands off `cmake --build <dir>`. A
/// caller's own west options still go to west.
#[test]
fn a_repeated_west_build_does_not_configure_again() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let hand = plans[0].handoff.as_ref().expect("handoff");
    assert_eq!(hand.program, "west");
    let rec = hand
        .args
        .last()
        .map(|a| a.to_string_lossy().into_owned())
        .expect("args");
    let digest = rec
        .strip_prefix("-DNROS_WEST_CONFIGURE_SHA256=")
        .unwrap_or_else(|| panic!("the configure records its digest last: {}", hand.display()));

    let dir = tmp
        .path()
        .join("build/zephyr-zenoh/demo_bringup__zephyr_west");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("build.ninja"), "").unwrap();
    std::fs::write(
        dir.join("CMakeCache.txt"),
        format!("NROS_WEST_CONFIGURE_SHA256:UNINITIALIZED={digest}\n"),
    )
    .unwrap();

    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let hand = plans[0].handoff.as_ref().expect("handoff");
    let line = hand.display();
    assert_eq!(hand.program, "cmake", "{line}");
    assert!(
        line.ends_with(&format!("cmake --build {}", dir.display())),
        "a repeat builds the configured dir: {line}"
    );

    let mut a = args(tmp.path(), &["zephyr"]);
    a.native_args = vec!["-t".into(), "run".into()];
    let plans = plan_builds(&a).expect("resolves");
    assert_eq!(
        plans[0].handoff.as_ref().expect("handoff").program,
        "west",
        "a caller's west option goes to west"
    );
}

#[test]
fn a_west_image_builds_in_its_own_dir_unless_the_caller_names_one() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let hand = plans[0].handoff.as_ref().expect("handoff");
    let line = hand.display();
    let want = tmp
        .path()
        .join("build/zephyr-zenoh/demo_bringup__zephyr_west");
    assert!(
        line.contains(&format!("-d {} ", want.display())),
        "the image's own build dir, before the application: {line}"
    );
    assert!(
        !line.contains(&format!("-d {} ", tmp.path().join("build").display())),
        "never the workspace's own build/: {line}"
    );

    let mut a = args(tmp.path(), &["zephyr"]);
    a.native_args = vec!["-d".into(), "/elsewhere/bld".into()];
    let plans = plan_builds(&a).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(line.contains("-d /elsewhere/bld"), "{line}");
    assert_eq!(
        line.matches(" -d ").count(),
        1,
        "the caller's -d wins and is the only one: {line}"
    );
}

/// Issue 1867 — the west handoff names THIS checkout as the image's `nros`
/// module. The store workspace's manifest project carries none (issue 1258), so
/// a plan without the flag aborted at Kconfig on `undefined symbol NROS`. The
/// value is the checkout ROOT, physical, never `<root>/zephyr`.
#[test]
fn a_west_image_names_this_checkout_as_its_nros_module() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let root = std::fs::canonicalize(repo_root()).unwrap();
    let want = format!("-DZEPHYR_EXTRA_MODULES={}", root.display());
    assert!(line.contains(&want), "{want} missing: {line}");
    assert!(
        !line.contains(&format!("{want}/zephyr")),
        "the module ROOT, not its zephyr/ subdirectory: {line}"
    );
    let (_, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    assert!(
        cmake_zone.contains(&want),
        "a cmake -D belongs after `--`: {line}"
    );
}

/// Issue 1998 — the west handoff names the root the generated app's
/// `find_package(nano_ros)` imports, as the cmake roads do since issue 1304.
/// Nothing exports `nano_ros_ROOT` since RFC-0103 D6, so a west configure
/// without it died with "Could not find a package configuration file provided
/// by nano_ros". A caller's own `-Dnano_ros_ROOT` comes later on the line and
/// wins.
#[test]
fn a_west_image_names_the_nano_ros_root_its_app_imports() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (_, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    let value = cmake_zone
        .split(' ')
        .find_map(|a| a.strip_prefix("-Dnano_ros_ROOT="))
        .unwrap_or_else(|| panic!("no -Dnano_ros_ROOT after `--`: {line}"));
    assert_eq!(
        std::fs::canonicalize(value).unwrap(),
        std::fs::canonicalize(repo_root()).unwrap(),
        "the root is this checkout: {line}"
    );

    let mut a = args(tmp.path(), &["zephyr"]);
    a.native_args = vec!["-Dnano_ros_ROOT=/elsewhere".into()];
    let plans = plan_builds(&a).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let ours = line.find(&format!("-Dnano_ros_ROOT={value}"));
    let theirs = line.find("-Dnano_ros_ROOT=/elsewhere");
    assert!(
        matches!((ours, theirs), (Some(o), Some(t)) if o < t),
        "the caller's root comes last, so cmake takes it: {line}"
    );
}

/// Issue 2314 — the west handoff names the WORKSPACE, for a Rust entry's
/// `nros::main!`. zephyr-lang-rust owns the cargo command, so the cargo roads'
/// settings-file row cannot reach it; without this the pkg-index walk stopped
/// at the generated entry's own `[workspace]` table ("pkg `<bringup>` not
/// found … Known pkgs: []") in any workspace with no `.colcon_workspace`.
#[test]
fn a_west_image_names_its_workspace_root() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (_, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    let value = cmake_zone
        .split(' ')
        .find_map(|a| a.strip_prefix("-DNROS_WORKSPACE_ROOT="))
        .unwrap_or_else(|| panic!("no -DNROS_WORKSPACE_ROOT after `--`: {line}"));
    assert_eq!(
        std::path::Path::new(value),
        std::fs::canonicalize(tmp.path()).unwrap(),
        "the workspace, absolute: {line}"
    );
}

/// Issue 1519 — the image authors the NANO-ROS id (`zephyr`, above) and `-b`
/// is the descriptor's `[board.zephyr] west_board`. Authoring that framework
/// string instead used to work only because the descriptor also listed it as
/// a name; it is refused now, naming the id to write, before any plan exists.
#[test]
fn an_image_authoring_the_framework_board_string_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &text.replace(
            "[image.zephyr]\nboard = \"zephyr\"",
            "[image.zephyr]\nboard = \"native_sim/native/64\"",
        ),
    );
    let e = plan_builds(&args(tmp.path(), &["zephyr"])).expect_err("framework id on an image");
    let msg = format!("{e:#}");
    assert!(msg.contains("[image.zephyr] board"), "{msg}");
    assert!(msg.contains("board = \"zephyr\""), "names the fix: {msg}");
}

#[test]
fn several_images_and_no_default_lists_them_and_fails() {
    // RFC-0065 D1 — never guess. PlatformIO builds every environment when none
    // is named; here that would be an expensive way to learn the default.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let e = plan_builds(&args(tmp.path(), &[])).expect_err("must not guess");
    let msg = format!("{e:#}");
    assert!(msg.contains("demo_bringup:linux"), "{msg}");
    assert!(msg.contains("demo_bringup:zephyr"), "{msg}");
    assert!(msg.contains("default_images"), "offers the fix: {msg}");
}

#[test]
fn default_images_removes_the_ambiguity() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &text.replace(
            "domain_id = 0",
            "domain_id = 0\ndefault_images = [\"zephyr\"]",
        ),
    );
    let plans = plan_builds(&args(tmp.path(), &[])).expect("resolves");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].driver, Driver::West);
}

#[test]
fn an_authored_workspace_root_builds_and_is_never_touched() {
    // GitHub #7057 — a repository with its own root `[workspace]` is an
    // ordinary layout. The generated entry carries its own `[workspace]`
    // table, so the user's root never claims it, and the image plans as it
    // would without one. The root is the user's file: nothing rewrites it.
    // (The build itself is the `workspace-root-workspace-inherit` fixture row.)
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let authored = "[workspace]\nmembers = [\"src/talker_pkg\", \"src/helper\"]\n";
    write(&tmp.path().join("Cargo.toml"), authored);

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("an authored root is no refusal");
    assert_eq!(plans[0].driver, Driver::Cargo);
    // The entry under build/<coord>/ is still the cargo root the handoff
    // names; the user's root is never handed to cargo. (That the entry carries
    // its own `[workspace]` table, which is what keeps the user's root from
    // claiming it, is `builder::entry`'s to pin.)
    let shown = plans[0].handoff.as_ref().expect("stage 4 ran").display();
    assert!(
        shown.contains("--manifest-path build/posix-zenoh/linux_entry/Cargo.toml"),
        "{shown}"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("Cargo.toml")).unwrap(),
        authored,
        "an authored root must survive byte-for-byte"
    );
}

#[test]
fn a_stale_generated_workspace_root_is_removed() {
    // Every checkout that ran the phase-383 builder carries a gitignored
    // generated root. It is our own output, and left in place it breaks the
    // entry below it, so the next build removes it.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("Cargo.toml"),
        "# GENERATED by `nros build` (phase-383 W3.a) — DO NOT EDIT.\n[workspace]\n\
         members = [\"src/talker_pkg\"]\n",
    );
    plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert!(!tmp.path().join("Cargo.toml").exists());
}

#[test]
fn a_cargo_image_names_its_manifest_and_its_settings_file_and_writes_no_root() {
    // RFC-0098 D1/D9. No `<ws>/Cargo.toml`: the entry under build/<coord>/ is
    // its own cargo root, and every setting reaches cargo through ONE file
    // named on the command line. No `--target`, no `-p`, no env on the handoff
    // — each of those was a second carrier.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::Cargo);
    let hand = plans[0].handoff.as_ref().expect("stage 4 ran");
    let shown = hand.display();
    assert!(
        shown.contains("--manifest-path build/posix-zenoh/linux_entry/Cargo.toml"),
        "{shown}"
    );
    assert!(
        shown.contains("--config build/posix-zenoh/linux_entry/nros-cargo.toml"),
        "{shown}"
    );
    assert!(!shown.contains("--target "), "{shown}");
    assert!(!shown.contains(" -p "), "{shown}");
    // The one env a handoff may carry is the toolchain pin, and whether it
    // does is the CALLER's environment's call (`preflight::default_pin_for`:
    // a set RUSTUP_TOOLCHAIN is kept, an unset one in a dir rustup answers
    // `(default)` for gets the pin). So this asserts no OTHER env, under
    // either (#5388: a runner that left RUSTUP_TOOLCHAIN unset made it red).
    assert!(
        hand.env.iter().all(|(k, _)| k == "RUSTUP_TOOLCHAIN"),
        "facts ride the settings file: {shown}"
    );

    assert!(
        !tmp.path().join("Cargo.toml").exists(),
        "a workspace has no root build file"
    );
    let settings = std::fs::read_to_string(
        tmp.path()
            .join("build/posix-zenoh/linux_entry/nros-cargo.toml"),
    )
    .expect("the settings file is written by stage 4");
    assert!(
        settings.contains("target-dir = \"linux_entry/target\""),
        "{settings}"
    );
    assert!(
        !settings.contains(tmp.path().to_str().unwrap()),
        "no absolute path (W3.c): {settings}"
    );
}

#[test]
fn a_cross_image_carries_its_triple_in_the_settings_file_not_on_the_command_line() {
    // The freertos board states its triple only as a `[target.<triple>]` header
    // (issue 0951 infers it). It used to reach cargo as `--target`; now the
    // settings file is the one carrier.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &format!("{text}\n[image.freertos]\nboard = \"mps2-an385-freertos\"\n"),
    );
    let plans = plan_builds(&args(tmp.path(), &["freertos"])).expect("resolves");
    let shown = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(!shown.contains("--target "), "{shown}");
    let settings = std::fs::read_to_string(
        tmp.path()
            .join("build/freertos-zenoh/freertos_entry/nros-cargo.toml"),
    )
    .expect("settings written");
    assert!(
        settings.contains("target = \"thumbv7m-none-eabi\""),
        "{settings}"
    );
    assert!(
        settings.contains("-Tmps2_an385.ld"),
        "the board's link flags: {settings}"
    );
    // phase-528 W2 — the cargo `runner` is rendered from the board's
    // `[board.run.qemu]`, so `cargo run --config <this file>` still boots it.
    assert!(
        settings.contains(
            "runner = \"qemu-system-arm -cpu cortex-m3 -machine mps2-an385 -display none \
             -icount shift=auto -semihosting-config enable=on,target=native \
             -nic user,model=lan9118 -kernel\""
        ),
        "the board's runner: {settings}"
    );
    // Issue 1811 — the board facts reach a workspace image too. Without
    // `NROS_BOARD_TOML` the board crate compiled the platform default network
    // (192.0.3.10) into a QEMU image that now boots on SLIRP, and it never
    // reached its router.
    assert!(
        settings.contains("NROS_BOARD_TOML = { value = ")
            && settings.contains("nros-board-mps2-an385-freertos/nros-board.toml"),
        "the board descriptor, as a path row: {settings}"
    );
    assert!(
        settings.contains("NROS_BOARD = \"mps2-an385-freertos\""),
        "{settings}"
    );
}

#[test]
fn zephyr_overlays_go_through_extra_conf_file_never_conf_file() {
    // phase-383 W5.a, and the correction that produced it: Zephyr's
    // configuration_files.cmake puts boards/ and socs/ auto-discovery inside
    // `if(NOT DEFINED CONF_FILE)`, so passing CONF_FILE suppresses both. Our
    // own zephyr entries suppress it today.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let bd = tmp
        .path()
        .join("src/demo_bringup/boards/native_sim_native_64");
    write(&bd.join("prj.conf"), "CONFIG_X=y\n");
    write(&bd.join("prj-edf.conf"), "CONFIG_SCHED_DEADLINE=y\n");
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &text.replace(
            "[image.zephyr]\nboard = \"zephyr\"",
            "[image.zephyr]\nboard = \"zephyr\"\nconf = [\"prj-edf.conf\"]",
        ),
    );

    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let shown = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(shown.contains("-DEXTRA_CONF_FILE="), "{shown}");
    assert!(shown.contains("prj-edf.conf"), "{shown}");
    assert!(
        shown.contains("-DAPPLICATION_CONFIG_DIR="),
        "the board config dir must be named: {shown}"
    );
    assert!(
        !shown.contains("-DCONF_FILE="),
        "CONF_FILE would suppress boards/ and socs/ discovery: {shown}"
    );
}

/// Issue 1288 — a board PACKAGE's own Zephyr files (`fvp-aemv8r-smp` carries a
/// base `prj.conf` plus `boards/<board>.{conf,overlay}`) reach a GENERATED
/// application on the `west build` line, ahead of the image's `conf`, which is
/// the position `nano_ros_use_board()` gives them in a hand-written one. That
/// call was the only reason `realtime-cpp/src/fvp_entry` was hand-written.
#[test]
fn a_generated_west_application_gets_the_board_packages_files() {
    assert!(
        nros_cli_core::orchestration::model_location::launch_resolver_bin().is_some(),
        "nros-launch-resolve not found — run `just setup-launch-resolve`, or point \
         $NROS_LAUNCH_RESOLVE at one. Generating the application needs a \
         SystemModel, and this test is about the generated road."
    );
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/demo_bringup/launch/system.launch.xml"),
        "<launch>\n  <node pkg=\"talker_pkg\" exec=\"talker\" name=\"talker\"/>\n</launch>\n",
    );
    let bd = tmp
        .path()
        .join("src/demo_bringup/boards/fvp_baser_aemv8r_fvp_aemv8r_aarch64_smp");
    write(&bd.join("prj.conf"), "CONFIG_X=y\n");
    write(&bd.join("prj-image.conf"), "CONFIG_Y=y\n");
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &format!("{text}\n[image.fvp]\nboard = \"fvp-aemv8r-smp\"\nconf = [\"prj-image.conf\"]\n"),
    );

    let plans = plan_builds(&args(tmp.path(), &["fvp"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(
        line.contains(
            &tmp.path()
                .join("build/zephyr-zenoh/fvp_entry")
                .display()
                .to_string()
        ),
        "the application is the generated one: {line}"
    );
    let board_dir = repo_root().join("packages/boards/nros-board-zephyr/boards/fvp-aemv8r-smp");
    let pos = |needle: &Path| {
        line.find(&needle.display().to_string())
            .unwrap_or_else(|| panic!("{} missing from: {line}", needle.display()))
    };
    // #6107 -- the board package's files ride NROS_BOARD_CONF_FILE (the
    // module merges them AHEAD of the application's CONF_FILE, so the
    // bringup's `prj.conf` overrides its board); the image's own fragment is
    // the extra, which overrides both.
    let base = pos(&board_dir.join("prj.conf"));
    let per_board = pos(&board_dir.join("boards/fvp_baser_aemv8r_fvp_aemv8r_aarch64_smp.conf"));
    let image_conf = pos(&bd.join("prj-image.conf"));
    let board_arg = pos(Path::new("-DNROS_BOARD_CONF_FILE="));
    let extra_arg = pos(Path::new("-DEXTRA_CONF_FILE="));
    assert!(
        board_arg < base && base < per_board && per_board < extra_arg && extra_arg < image_conf,
        "the board's base and per-board files on NROS_BOARD_CONF_FILE, the image's own \
         fragment on EXTRA_CONF_FILE: {line}"
    );
    assert!(
        line.contains(&format!(
            "-DNROS_BOARD_DTC_OVERLAY_FILE={}",
            board_dir
                .join("boards/fvp_baser_aemv8r_fvp_aemv8r_aarch64_smp.overlay")
                .display()
        )),
        "{line}"
    );

    // The negative half: the `zephyr` descriptor carries no such files, so its
    // image's line names none — the rule adds what EXISTS, never a guess.
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(!line.contains("packages/boards"), "{line}");
}

/// phase-478 I24 (GitHub #4067) -- every configure `nros build` starts names
/// THIS binary as the codegen tool. A build dir caches `_NANO_ROS_CODEGEN_TOOL`
/// on its first configure and the cmake modules honor a cached value, so a dir
/// first configured by an in-tree CLI kept running it after a release CLI ran
/// `nros build` into it ("in-tree nros CLI is STALE"). The invoking binary is
/// the truth: the cmake road's configure and the west road's cmake zone both
/// carry it, and a caller's own `-D_NANO_ROS_CODEGEN_TOOL` comes later and wins.
#[test]
fn every_configure_names_the_invoking_nros_as_the_codegen_tool() {
    let want = nros_cli_core::builder::codegen_tool_arg().expect("this binary is locatable");
    let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    assert_eq!(want, nros_cli_core::builder::codegen_tool_arg_for(&exe));

    // The cmake road.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake);
    let cfg = plans[0].configure.as_ref().expect("configure").display();
    assert!(cfg.contains(&want), "{want} missing: {cfg}");

    let mut a = args(tmp.path(), &["linux"]);
    a.cmake_args = vec!["-D_NANO_ROS_CODEGEN_TOOL=/elsewhere/nros".into()];
    let plans = plan_builds(&a).expect("resolves");
    let cfg = plans[0].configure.as_ref().expect("configure").display();
    let ours = cfg.find(&want);
    let theirs = cfg.find("-D_NANO_ROS_CODEGEN_TOOL=/elsewhere/nros");
    assert!(
        matches!((ours, theirs), (Some(o), Some(t)) if o < t),
        "the caller's tool comes last, so cmake takes it: {cfg}"
    );

    // The west road: after `--`, where a cmake -D belongs.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (_, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    assert!(
        cmake_zone.contains(&want),
        "{want} missing after `--`: {line}"
    );
}

/// Issue 2629 — an FVP image's model parameters reach Zephyr's configure as
/// `ARMFVP_EXTRA_FLAGS`, the one place both run roads read them back from:
/// `west build -t run` runs the `run_armfvp` target `armfvp.cmake` writes, and
/// `nros run`'s fvp runner runs that same target and adds no flag of its own
/// (`nros_runner_fvp`'s `the_runner_adds_no_model_flag_of_its_own`). The
/// board's parameters come first, then the image's `nic`, then its `params`.
#[test]
fn an_fvp_image_hands_its_model_parameters_to_the_configure() {
    assert!(
        nros_cli_core::orchestration::model_location::launch_resolver_bin().is_some(),
        "nros-launch-resolve not found — run `just setup-launch-resolve`, or point \
         $NROS_LAUNCH_RESOLVE at one. Generating the application needs a \
         SystemModel, and this test is about the generated road."
    );
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/demo_bringup/launch/system.launch.xml"),
        "<launch>\n  <node pkg=\"talker_pkg\" exec=\"talker\" name=\"talker\"/>\n</launch>\n",
    );
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &format!(
            "{text}\n[image.fvp]\nboard = \"fvp-aemv8r-smp\"\n\
             [image.fvp.run]\nnic = {{ tap = \"tap0\" }}\n\
             [image.fvp.run.fvp]\nparams = [\"bp.pl011_uart1.out_file=trace.log\"]\n"
        ),
    );

    let plans = plan_builds(&args(tmp.path(), &["fvp"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(
        line.contains(
            "-DARMFVP_EXTRA_FLAGS=-C;bp.smsc_91c111.enabled=1;-C;bp.smsc_91c111.promiscuous=1;\
             -C;bp.hostbridge.userNetworking=0;-C;bp.hostbridge.interfaceName=tap0;\
             -C;bp.pl011_uart1.out_file=trace.log"
        ),
        "the board's, then the nic's, then the image's: {line}"
    );

    // An image on a board that is no FVP names no model, and its `params`
    // are refused rather than dropped.
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(!line.contains("ARMFVP_EXTRA_FLAGS"), "{line}");
    write(
        &sys,
        &format!("{text}\n[image.zephyr.run.fvp]\nparams = [\"a=1\"]\n"),
    );
    let e = plan_builds(&args(tmp.path(), &["zephyr"])).expect_err("refused");
    assert!(
        format!("{e:#}").contains("only an `fvp:` board reads them"),
        "{e:#}"
    );
}

#[test]
fn a_cmake_workspace_gets_a_root_under_build_unlike_cargo() {
    // The asymmetry RFC-0065 D3 now records: cmake has no root/member hierarchy
    // rule, so its generated root DOES live at build/<coord>/ where D8 wants
    // every artefact. Only cargo is pinned to the workspace root.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    // Give a package a CMakeLists so the workspace crosses languages: cmake
    // wins whenever it does (RFC-0024 §6.3).
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake, "cmake wins a mixed graph");

    // The cmake coordinate carries the BOARD as well as the platform (W10.a):
    // one board per CMake cache, and `examples/workspaces/c` has two boards on
    // the freertos platform. It names the BRINGUP (issue 2287), then the image
    // (issue 2702).
    let generated = tmp
        .path()
        .join("build/posix-zenoh-linux-demo_bringup-linux/CMakeLists.txt");
    assert!(generated.is_file(), "root written under build/");
    let body = std::fs::read_to_string(&generated).unwrap();
    assert!(body.contains("nano_ros_workspace("), "{body}");
    assert!(body.contains("ORDER_FROM_DEPENDS"), "{body}");
    assert!(body.contains("talker_pkg"), "{body}");
    assert!(
        !body.contains(tmp.path().to_str().unwrap()),
        "no absolute path (W3.c): {body}"
    );

    // Two steps for cmake, and they are distinct: the CONFIGURE writes the
    // build system, the HANDOFF builds it. They used to be one, and it was the
    // configure — so `nros build` on a cmake workspace produced no binary at
    // all. CMake cannot do both in one invocation at the 3.22 floor.
    let cfg = plans[0].configure.as_ref().expect("configure").display();
    assert!(
        cfg.starts_with("cmake -S build/posix-zenoh-linux-demo_bringup-linux"),
        "{cfg}"
    );
    assert!(
        cfg.contains("-B build/posix-zenoh-linux-demo_bringup-linux/cmake"),
        "{cfg}"
    );

    let shown = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(
        shown.starts_with("cmake --build build/posix-zenoh-linux-demo_bringup-linux/cmake"),
        "the handoff must BUILD, not configure: {shown}"
    );

    // The cargo driver's only pre-step is resolving the lock of the entry it
    // generated — never a cmake configure; a stray one would mean the field is
    // being set by shape rather than by need.
    let tmp2 = tempfile::tempdir().unwrap();
    fixture(tmp2.path());
    let cargo_plans = plan_builds(&args(tmp2.path(), &["linux"])).expect("plans");
    if let Some(pre) = &cargo_plans[0].configure {
        // A toolchain pin may lead the line, by the caller's environment (see
        // the cargo handoff test above); nothing else may.
        assert!(
            pre.env.iter().all(|(k, _)| k == "RUSTUP_TOOLCHAIN"),
            "{}",
            pre.display()
        );
        let shown = pre.display();
        // `display` prints each env pair as one `K=V ` word before the program.
        let line = shown.splitn(pre.env.len() + 1, ' ').last().unwrap_or("");
        assert!(
            line.starts_with("cargo update --workspace"),
            "cargo's pre-step resolves the generated entry's lock: {}",
            pre.display()
        );
    }
}

/// Issue 2287 — two bringups on ONE board get two cmake build dirs.
///
/// The generated root is per bringup (`nano_ros_workspace(SYSTEM <bringup>)`
/// and that bringup's entries), and so is the shared runtime's sizing
/// descriptor. When the coordinate named no bringup, building `other` after
/// `demo` rewrote `demo`'s root in place, and the next `demo` build
/// reconfigured and recompiled the whole Rust runtime. Measured on
/// `examples/workspaces/c`: 22–32 s per switch.
///
/// Configure `demo`, then `other`, then `demo` again: `demo`'s root must be
/// the same file, untouched by `other`, so its cmake tree has nothing to redo.
#[test]
fn two_bringups_on_one_board_never_share_a_cmake_build_dir() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    write(
        &tmp.path().join("src/other_bringup/package.xml"),
        &pkg_xml("other_bringup"),
    );
    write(
        &tmp.path().join("src/other_bringup/system.toml"),
        "[system]\nname = \"other\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
         [image_defaults]\nrmw = \"zenoh\"\n\n\
         [image.other_linux]\nboard = \"linux\"\n",
    );

    let plan = |qual: &str| {
        let plans = plan_builds(&args(tmp.path(), &[qual])).expect("resolves");
        assert_eq!(plans[0].driver, Driver::CMake, "{qual}");
        plans[0]
            .cmake_build_dir
            .clone()
            .expect("a cmake image names its build dir")
    };
    let root_of = |build_dir: &str| {
        tmp.path()
            .join(build_dir)
            .parent()
            .expect("the root sits above cmake/")
            .join("CMakeLists.txt")
    };

    let demo = plan("demo_bringup:linux");
    let demo_root = root_of(&demo);
    let before = std::fs::read_to_string(&demo_root).expect("demo's root written");
    let stamp = std::fs::metadata(&demo_root).unwrap().modified().unwrap();
    assert!(before.contains("demo_bringup"), "{before}");

    let other = plan("other_bringup:other_linux");
    assert_ne!(demo, other, "each bringup owns its build dir");
    let other_body = std::fs::read_to_string(root_of(&other)).expect("other's root written");
    assert!(other_body.contains("other_bringup"), "{other_body}");

    assert_eq!(
        std::fs::read_to_string(&demo_root).unwrap(),
        before,
        "building `other` must not rewrite `demo`'s root"
    );
    assert_eq!(
        std::fs::metadata(&demo_root).unwrap().modified().unwrap(),
        stamp,
        "building `other` must not touch `demo`'s root"
    );

    // And back: the same dir, the same root, still untouched.
    assert_eq!(plan("demo_bringup:linux"), demo);
    assert_eq!(std::fs::read_to_string(&demo_root).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&demo_root).unwrap().modified().unwrap(),
        stamp,
        "switching back finds `demo`'s root as it was left"
    );
}

/// Issue 2343 — a persistent tree keeps the pre-2287 cmake root, and a build
/// at the bringup-keyed coordinate retires it.
///
/// Issue 2287 moved `build/<key>/cmake` to `build/<key>-<bringup>/cmake`. A
/// tree that outlives the change (the tier-2 nightly's runner) kept the old
/// root beside the new one, both holding the entry's binary, and the entity
/// census refused: "names a binary in 2 image roots". The build that writes
/// the new root removes the old one when, and only when, it is positively a
/// root `nros build` generated: its `CMakeLists.txt` opens with the generated
/// header and names a bringup. A same-named directory without that mark, and
/// anything else under `build/`, is left alone.
#[test]
fn a_build_retires_the_pre_2287_cmake_root_beside_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    let build = tmp.path().join("build");
    let plan = || {
        let plans = plan_builds(&args(tmp.path(), &["demo_bringup:linux"])).expect("resolves");
        assert_eq!(plans[0].driver, Driver::CMake);
        plans[0].cmake_build_dir.clone().expect("a cmake build dir")
    };

    // The new coordinate, and the legacy one it was before issue 2287.
    let current = plan();
    let current_root = tmp.path().join(&current);
    let current_root = current_root.parent().unwrap().to_path_buf();
    let new_name = current_root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let key = new_name
        .strip_suffix("-demo_bringup-linux")
        .expect("the coordinate ends in its bringup and its image")
        .to_string();
    let legacy = build.join(&key);
    let entry = "linux_entry";
    write(&current_root.join("cmake").join(entry), "new binary");

    // Something unrelated under build/ that must survive every build.
    write(&build.join("unrelated/cmake").join(entry), "not ours");
    let unrelated = build.join("unrelated/cmake").join(entry);

    // 1. A directory of the legacy name that `nros build` did NOT write: a
    //    hand-made cmake project. Not marked, so never removed.
    write(&legacy.join("CMakeLists.txt"), "project(mine)\n");
    write(
        &legacy.join("cmake/CMakeCache.txt"),
        "CMAKE_PROJECT_NAME:STATIC=mine\n",
    );
    plan();
    assert!(
        legacy.join("CMakeLists.txt").is_file() && legacy.join("cmake/CMakeCache.txt").is_file(),
        "a legacy-named dir without the generated mark is not nano-ros's to delete"
    );
    std::fs::remove_dir_all(&legacy).unwrap();

    // 2. The real pre-2287 root, as the runner's tree holds it. Written for a
    //    DIFFERENT bringup: before 2287 every bringup on this key shared it, so
    //    any bringup's build retires it. A west dir nested under the same name
    //    (the cargo/west `coordinate` can coincide) is not the root's to take.
    write(
        &legacy.join("CMakeLists.txt"),
        "# GENERATED by `nros build` (phase-383 W4) — DO NOT EDIT.\n#\n\
         cmake_minimum_required(VERSION 3.22)\n\
         project(other_bringup_nros_workspace LANGUAGES C CXX)\n\
         find_package(nano_ros REQUIRED COMPONENTS workspace)\n\
         nano_ros_workspace(\n    WORKSPACE_ROOT \"../..\"\n    BACKEND  zenoh\n    \
         PLATFORM \"posix\"\n    SYSTEM   other_bringup\n    ORDER_FROM_DEPENDS\n    SUBDIRS\n)\n",
    );
    write(
        &legacy.join("cmake/CMakeCache.txt"),
        "CMAKE_PROJECT_NAME:STATIC=other_bringup_nros_workspace\n",
    );
    write(&legacy.join("cmake").join(entry), "stale binary");
    write(&legacy.join("nros-image-env.toml"), "[env]\n");
    write(&legacy.join("other_bringup__x_west/keep"), "west");

    // Before the build, both roots hold the entry: the nightly's refusal.
    let roots_with_entry = || -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(&build)
            .unwrap()
            .flatten()
            .map(|e| e.path().join("cmake").join(entry))
            .filter(|p| p.is_file() && !p.starts_with(build.join("unrelated")))
            .collect();
        v.sort();
        v
    };
    assert_eq!(roots_with_entry().len(), 2, "{:?}", roots_with_entry());

    assert_eq!(plan(), current, "the build keeps its bringup-keyed dir");

    assert!(
        !legacy.join("cmake").exists(),
        "the legacy binary dir is gone"
    );
    assert!(
        !legacy.join("CMakeLists.txt").exists(),
        "the legacy root is gone"
    );
    assert!(!legacy.join("nros-image-env.toml").exists());
    assert_eq!(
        roots_with_entry(),
        vec![current_root.join("cmake").join(entry)],
        "one image root for the entry"
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join("other_bringup__x_west/keep")).unwrap(),
        "west",
        "what else lives under the legacy name is not the root's to remove"
    );
    assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "not ours");
    assert!(current_root.join("CMakeLists.txt").is_file());

    // With nothing else in it, the emptied dir goes too, and a build with no
    // legacy root is a no-op.
    std::fs::remove_dir_all(legacy.join("other_bringup__x_west")).unwrap();
    write(
        &legacy.join("CMakeLists.txt"),
        &std::fs::read_to_string(current_root.join("CMakeLists.txt")).unwrap(),
    );
    plan();
    assert!(!legacy.exists(), "an emptied legacy dir is removed");
    plan();
    assert_eq!(
        roots_with_entry(),
        vec![current_root.join("cmake").join(entry)]
    );
}

#[test]
fn a_materialized_entry_is_left_alone_and_still_builds() {
    // phase-383 W7.d. A decorative escape silently deletes capability, so the
    // property under test is that a materialised entry survives a build
    // untouched AND still reaches the handoff.
    use nros_cli_core::builder::materialize::{STAMP_FILE, Stamp, is_materialized};

    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let entry = tmp.path().join("src/linux_entry");
    write(
        &entry.join("Cargo.toml"),
        "[package]\nname = \"linux_entry\"\nversion = \"0.0.0\"\n",
    );
    write(&entry.join("src/main.rs"), "fn main() {}\n");
    Stamp::current("linux", "linux", "posix", "hosted-main")
        .write(&entry)
        .expect("stamp written");
    assert!(is_materialized(&entry));

    let before = std::fs::read_to_string(entry.join("src/main.rs")).unwrap();
    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert!(
        plans[0].handoff.is_some(),
        "a materialised entry still builds"
    );
    assert_eq!(
        std::fs::read_to_string(entry.join("src/main.rs")).unwrap(),
        before,
        "the builder must not touch an owned entry"
    );
    assert!(entry.join(STAMP_FILE).is_file(), "the stamp survives");
}

/// Issue 3050 -- a C/C++ west entry is generated too: it has no `Cargo.toml`,
/// only its `CMakeLists.txt` and `prj.conf`, and materialising it used to
/// report "no generated entry". Its CMakeLists paths, written relative to the
/// generated depth, are rebased to `src/<entry>/`.
#[test]
fn a_generated_cmake_only_entry_materialises_with_its_paths_rebased() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let generated = tmp.path().join("build/posix-zenoh/linux_entry");
    write(
        &generated.join("CMakeLists.txt"),
        "get_filename_component(NROS_IMAGE_SYSTEM_DIR\n    \
         \"${CMAKE_CURRENT_SOURCE_DIR}/../../../src/demo_bringup\" ABSOLUTE)\n",
    );
    write(&generated.join("prj.conf"), "CONFIG_NROS=y\n");

    pin_policy();
    nros_cli_core::cmd::materialize::run(nros_cli_core::cmd::materialize::Args {
        image: "linux".to_string(),
        workspace: Some(tmp.path().to_path_buf()),
        nano_ros_path: Some(repo_root()),
        force: false,
        sources: Default::default(),
    })
    .expect("a CMakeLists-only entry materialises");

    let entry = tmp.path().join("src/linux_entry");
    assert!(entry.join("prj.conf").is_file());
    assert!(
        !entry.join("Cargo.toml").exists(),
        "no manifest was invented"
    );
    let cmake = std::fs::read_to_string(entry.join("CMakeLists.txt")).unwrap();
    assert!(
        cmake.contains("\"${CMAKE_CURRENT_SOURCE_DIR}/../demo_bringup\""),
        "the bringup path is rebased to the owned depth: {cmake}"
    );
}

#[test]
fn a_materialized_entry_keeps_every_path_dependency_resolvable() {
    // issue 2175 — `nros materialize` copied the generated manifest verbatim,
    // so every `path =` written relative to `build/<coord>/<entry>/` pointed
    // one level too high from `src/<entry>/`, and the next build could not
    // load the manifest. Asserted on the files, not by running cargo: each
    // relative path must name a directory holding a `Cargo.toml`, which is
    // the first thing cargo's manifest load checks.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    // The fixture has no launch file, so no entry is generated; write one in
    // the generator's shape — paths relative to its own directory (phase-383
    // W3.c) — with a target dir beside it, as `nros build` leaves it.
    let generated = tmp.path().join("build/posix-zenoh/linux_entry");
    // Issue 3050 — the generator's REAL shape since issue 2322: a workspace
    // crate is reached through the entry's `_ws -> ../../..` link, which is a
    // link to a directory. This test used the pre-2322 `../../../src/…` form
    // and no link, so it passed while every real materialise failed.
    write(
        &generated.join("Cargo.toml"),
        "[package]\nname = \"linux_entry\"\nversion = \"0.0.0\"\n\n\
         [[bin]]\nname = \"linux_entry\"\npath = \"src/main.rs\"\n\n\
         [dependencies]\ntalker_pkg = { path = \"_ws/src/talker_pkg\" }\n\n\
         [workspace]\nexclude = [\"_ws\"]\n",
    );
    write(&generated.join("src/main.rs"), "fn main() {}\n");
    write(&generated.join("target/debug/linux_entry"), "");
    nros_cli_core::builder::paths::ensure_ws_link(&generated).expect("the entry's _ws link");
    assert!(generated.join("_ws/src/talker_pkg/Cargo.toml").is_file());

    pin_policy();
    nros_cli_core::cmd::materialize::run(nros_cli_core::cmd::materialize::Args {
        image: "linux".to_string(),
        workspace: Some(tmp.path().to_path_buf()),
        nano_ros_path: Some(repo_root()),
        force: false,
        sources: Default::default(),
    })
    .expect("materialises");

    let entry = tmp.path().join("src/linux_entry");
    assert!(
        !entry.join("target").exists(),
        "the generated entry's target dir is build state, not the entry"
    );
    assert!(
        entry.join("_ws").symlink_metadata().is_err(),
        "the generated entry's `_ws` link means nothing at `src/<entry>`"
    );
    let manifest: toml::Table = std::fs::read_to_string(entry.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let deps = manifest["dependencies"]
        .as_table()
        .expect("a [dependencies] table");
    let mut checked = 0;
    for (name, dep) in deps {
        let Some(path) = dep.get("path").and_then(|p| p.as_str()) else {
            continue;
        };
        assert!(
            entry.join(path).join("Cargo.toml").is_file(),
            "`{name}` = {{ path = \"{path}\" }} does not resolve from {}",
            entry.display()
        );
        checked += 1;
    }
    assert!(
        checked > 0,
        "the generated entry carries path deps to check"
    );
}

#[test]
fn shape_drift_on_a_materialized_entry_warns_and_never_errors() {
    // W7.c — autoware-safety-island will hold a materialised entry forever by
    // design; erroring would break a legitimate downstream permanently.
    use nros_cli_core::builder::materialize::{Stamp, check};

    let tmp = tempfile::tempdir().unwrap();
    let entry = tmp.path().join("src/freertos_entry");
    std::fs::create_dir_all(&entry).unwrap();
    Stamp::current("freertos", "mps2-an385-freertos", "freertos", "board-run")
        .write(&entry)
        .unwrap();

    // The board now needs a different shape.
    let now = Stamp::current(
        "freertos",
        "mps2-an385-freertos",
        "freertos",
        "zephyr-staticlib",
    );
    let warnings = check(&entry, &now);
    assert!(!warnings.is_empty(), "drift is detected");
    assert!(
        warnings[0].contains("nros materialize"),
        "and names the fix: {warnings:?}"
    );
}

#[test]
fn a_cargo_image_generates_an_entry_from_the_launch_file() {
    // phase-383 W3.b — D4's headline claim. The node deps are DERIVED: the
    // launch file names talker_pkg, so that is what the entry links.
    //
    // Issue 1411 — the precondition, stated LOUDLY and up front. Generating the
    // entry needs a SystemModel, which needs `nros-launch-resolve`; without it
    // the builder warns and carries on, which is right for a build and useless
    // for this test, whose whole subject is what the generator derives. This
    // file's own header says why the tolerant version was wrong: "a test that
    // SKIPS when the binary is absent reports PASS on the very host it was
    // meant to warn about". Six sibling tests in this crate state the same
    // precondition the same way.
    //
    // Asked through `launch_resolver_bin`, which is the ladder the code under
    // test uses ($NROS_LAUNCH_RESOLVE, the owning or compiling checkout, $NROS_HOME/bin) — a
    // hand-written path here could disagree with it in either direction.
    assert!(
        nros_cli_core::orchestration::model_location::launch_resolver_bin().is_some(),
        "nros-launch-resolve not found — run `just setup-launch-resolve`, or point \
         $NROS_LAUNCH_RESOLVE at one. This test cannot answer its question without \
         it, and must say so rather than pass quietly."
    );
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/demo_bringup/launch/system.launch.xml"),
        "<launch>\n  <node pkg=\"talker_pkg\" exec=\"talker\" name=\"talker\"/>\n</launch>\n",
    );

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert!(plans[0].handoff.is_some());

    let entry = tmp.path().join("build/posix-zenoh/linux_entry");
    let manifest_path = entry.join("Cargo.toml");
    // Issue 1411 — the ARTIFACT, never the directory holding it. This read
    // `if !entry.is_dir()` and fell back to a weaker assertion, on the premise
    // that the entry generator is the only thing that creates that directory.
    // RFC-0098 D1 (phase-445 W4/W5, carried into phase-454) ended that: the
    // image's `nros-cargo.toml` lands in `build/<coord>/<entry>/` too, and
    // `cmd::build` writes it on the failure path as well — so the directory
    // exists whether or not a package was generated, the fallback became
    // unreachable, and the read below panicked with a bare `NotFound` five
    // lines under a guard that read as though it handled exactly that.
    // `a_hand_written_entry_suppresses_generation` below already names the
    // file rather than the directory, for the same reason.
    assert!(
        manifest_path.is_file(),
        "no entry package was generated at {} — the settings file may be there \
         (it is written either way), but `Cargo.toml` is the artifact this test \
         is about",
        entry.display()
    );
    let manifest = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(
        manifest.contains("talker_pkg"),
        "derived from the launch: {manifest}"
    );
    assert!(manifest.contains("nros-board-linux"), "{manifest}");
    assert!(
        !manifest.contains("= \"/"),
        "no absolute dependency path (W3.c): {manifest}"
    );
    let src = std::fs::read_to_string(entry.join("src/main.rs")).unwrap();
    assert!(src.contains("nros::main!("), "{src}");
}

#[test]
fn a_hand_written_entry_suppresses_generation() {
    // RFC-0065 D13 — an un-migrated workspace keeps its entry, so the migration
    // is a DELETION rather than a cutover.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let hand = tmp.path().join("src/linux_entry");
    write(
        &hand.join("Cargo.toml"),
        "[package]\nname = \"linux_entry\"\nversion = \"0.0.0\"\n",
    );
    write(&hand.join("src/main.rs"), "// hand-written\n");

    plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    // The image's SETTINGS still land in `build/posix-zenoh/linux_entry/`
    // (RFC-0098 D1 — they belong to the image, whoever wrote its main); what
    // must not appear there is a generated PACKAGE.
    assert!(
        !tmp.path()
            .join("build/posix-zenoh/linux_entry/Cargo.toml")
            .exists(),
        "a hand-written entry must suppress generation"
    );
    assert_eq!(
        std::fs::read_to_string(hand.join("src/main.rs")).unwrap(),
        "// hand-written\n"
    );
}

#[test]
fn entries_for_other_boards_are_not_listed() {
    // phase-383 W8.b — autoware-safety-island has THREE FreeRTOS entries
    // (an536, posix, s32z2) and a freertos-posix build listed all three.
    // RFC-0065's Problem statement names this as one of the four jobs a
    // hand-written root does by hand.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    for (name, deploy) in [
        ("posix_entry", "linux"),
        ("other_entry", "s32z270-freertos"),
    ] {
        let d = tmp.path().join("src").join(name);
        write(&d.join("package.xml"), &pkg_xml(name));
        write(
            &d.join("CMakeLists.txt"),
            &format!("nano_ros_add_executable({name}\n    DEPLOY  {deploy})\n"),
        );
    }
    // A CMakeLists anywhere makes this a cmake workspace.
    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake);

    let body = std::fs::read_to_string(
        tmp.path()
            .join("build/posix-zenoh-linux-demo_bringup-linux/CMakeLists.txt"),
    )
    .unwrap();
    assert!(
        body.contains("posix_entry"),
        "the board's own entry: {body}"
    );
    assert!(
        !body.contains("other_entry"),
        "an entry for another board must not be listed: {body}"
    );
}

/// Issue 2777 -- a bringup-less workspace member that is a single-package
/// leaf (its own `system.toml` declares an image) is planned by the leaf road,
/// as `nros build` in its directory plans it: the cargo build gets the leaf's
/// generated settings (`--config <leaf>/build/<image>/nros-cargo.toml`), which
/// is what carries its sizing descriptor. The plain cargo arm gave it none, so
/// `local-msg-package`'s `rust_consumer` carved no parameter store.
#[test]
fn a_leaf_member_of_a_bringup_less_workspace_takes_the_leaf_road() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    write(&ws.join(".colcon_workspace"), "");
    write(&ws.join("src/app/package.xml"), &pkg_xml("app"));
    write(
        &ws.join("src/app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    );
    write(&ws.join("src/app/src/main.rs"), "fn main() {}\n");
    write(
        &ws.join("src/app/system.toml"),
        "[system]\nname = \"app\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.linux]\nboard = \"linux\"\n",
    );
    let plans = plan_builds(&args(ws, &[])).expect("a bringup-less workspace plans");
    let leaf = plans
        .iter()
        .find(|p| p.qualified.starts_with("app"))
        .unwrap_or_else(|| {
            panic!(
                "no plan for the leaf: {:?}",
                plans.iter().map(|p| &p.qualified).collect::<Vec<_>>()
            )
        });
    assert_eq!(leaf.qualified, "app:linux", "planned as the leaf's image");
    assert_eq!(leaf.driver, Driver::Cargo);
    let hand = leaf.handoff.as_ref().expect("a cargo handoff").display();
    assert!(
        hand.contains("--config") && hand.contains("nros-cargo.toml"),
        "the leaf's generated settings reach cargo: {hand}"
    );
}

/// A workspace with NO bringup builds package by package (RFC-0065 D1,
/// RFC-0098 D9, phase-445 W5) — `local-msg-package` / `workspace-shadowing`'s
/// shape. Before this, `nros build` refused it ("declares no `[image.*]`"), and
/// deleting their hand-written roots would have left them unbuildable.
#[test]
fn a_workspace_with_no_bringup_builds_each_package_in_its_own_build_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    write(&ws.join(".colcon_workspace"), "");
    // A C++ package, a cargo package, and an interface package.
    write(&ws.join("src/consumer/package.xml"), &pkg_xml("consumer"));
    write(
        &ws.join("src/consumer/CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.22)\nproject(consumer CXX)\n",
    );
    write(&ws.join("src/tool/package.xml"), &pkg_xml("tool"));
    write(
        &ws.join("src/tool/Cargo.toml"),
        "[package]\nname = \"tool\"\nversion = \"0.0.0\"\n",
    );
    write(
        &ws.join("src/my_msgs/package.xml"),
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>my_msgs</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n\
         <member_of_group>rosidl_interface_packages</member_of_group>\n</package>\n",
    );
    write(&ws.join("src/my_msgs/msg/Ping.msg"), "int32 x\n");
    write(
        &ws.join("src/my_msgs/CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.22)\nproject(my_msgs)\n",
    );

    let plans = plan_builds(&args(ws, &[])).expect("a bringup-less workspace plans");
    let names: Vec<&str> = plans.iter().map(|p| p.qualified.as_str()).collect();
    assert_eq!(
        names.len(),
        2,
        "the interface package is not built alone: {names:?}"
    );
    assert!(
        names.contains(&"consumer") && names.contains(&"tool"),
        "{names:?}"
    );

    let cmake = plans.iter().find(|p| p.qualified == "consumer").unwrap();
    assert_eq!(cmake.driver, Driver::CMake);
    let cfg = cmake
        .configure
        .as_ref()
        .expect("cmake configures first")
        .display();
    assert!(
        cfg.contains("-S build/consumer -B build/consumer/cmake"),
        "{cfg}"
    );
    let root = std::fs::read_to_string(ws.join("build/consumer/CMakeLists.txt"))
        .expect("the package's generated root");
    assert!(root.contains("\"src/consumer\""), "{root}");
    assert!(
        !root.contains("src/tool") && !root.contains("src/my_msgs"),
        "{root}"
    );
    assert!(!root.contains("SYSTEM"), "no bringup, no SYSTEM: {root}");

    let cargo = plans.iter().find(|p| p.qualified == "tool").unwrap();
    assert_eq!(cargo.driver, Driver::Cargo);
    let hand = cargo.handoff.as_ref().expect("handoff").display();
    assert!(hand.contains("--target-dir"), "{hand}");
    assert!(
        hand.contains("build/tool/target"),
        "its own build dir: {hand}"
    );
    assert!(!ws.join("CMakeLists.txt").exists() && !ws.join("Cargo.toml").exists());
}

/// A cargo package's lock is resolved before its `--frozen` build whenever the
/// lock is only a SEED, i.e. it does not name the package itself.
///
/// Planning seeds the lock from the pin set, and the fixture builder plans
/// every row before it builds it. A package-mode build that took "a lock file
/// exists" for "a resolved lock exists" therefore skipped the resolve on the
/// second plan. Its `--frozen` build then refused to add the package's own
/// path packages, which is how the `local_msg_pkg` and
/// `multi_package_workspace` compile-check rows failed on main.
#[test]
fn a_seeded_lock_is_still_resolved_before_a_package_build() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    write(&ws.join(".colcon_workspace"), "");
    write(&ws.join("src/tool/package.xml"), &pkg_xml("tool"));
    write(
        &ws.join("src/tool/Cargo.toml"),
        "[package]\nname = \"tool\"\nversion = \"0.0.0\"\n",
    );
    let resolve = |plans: &[nros_cli_core::cmd::build::ResolvedBuild]| {
        plans
            .iter()
            .find(|p| p.qualified == "tool")
            .expect("tool planned")
            .configure
            .as_ref()
            .map(|c| c.display())
    };
    let first = plan_builds(&args(ws, &[])).expect("first plan");
    let pre = resolve(&first).expect("a package with no lock resolves one first");
    assert!(pre.starts_with("cargo update --workspace"), "{pre}");

    // What the first plan left behind: a seed that names registry crates and
    // not the package. A second plan must still resolve it.
    write(
        &ws.join("src/tool/Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"libc\"\nversion = \"0.2.186\"\n\
         source = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
    );
    let second = plan_builds(&args(ws, &[])).expect("second plan");
    let pre = resolve(&second)
        .expect("a seed is not a resolved lock, so the build must resolve it first");
    assert!(pre.starts_with("cargo update --workspace"), "{pre}");

    // A lock cargo resolved names the package, and is left alone.
    write(
        &ws.join("src/tool/Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"tool\"\nversion = \"0.0.0\"\n",
    );
    let third = plan_builds(&args(ws, &[])).expect("third plan");
    assert_eq!(
        resolve(&third),
        None,
        "a resolved lock outside a checkout is the user's, so it is not re-resolved"
    );
}

/// A bringup keeps image mode, even with no image asked for by name: package
/// mode is for the workspace that has NO bringup, not a fallback for one that
/// forgot to declare an image.
#[test]
fn a_workspace_with_a_bringup_is_never_built_package_by_package() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let e = plan_builds(&args(tmp.path(), &[])).expect_err("two images, no default");
    let msg = format!("{e:#}");
    assert!(msg.contains("linux") && msg.contains("zephyr"), "{msg}");
}

#[test]
fn a_framework_entrys_cmakelists_does_not_make_a_workspace_mixed() {
    // phase-383 W8.a — nano-ros-rt-eval is pure Rust and holds exactly one
    // CMakeLists: src/zephyr_entry/CMakeLists.txt, which belongs to WEST.
    // Counting it routed every native image through cmake.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let z = tmp.path().join("src/zephyr_entry");
    write(&z.join("package.xml"), &pkg_xml("zephyr_entry"));
    write(&z.join("CMakeLists.txt"), "find_package(Zephyr REQUIRED)\n");
    // No `deploy` — retired (RFC-0098 D5). The fixture bringup's
    // `[image.zephyr]` claims this entry by the name `nros build` gives it
    // (`zephyr_entry`), and that image's board is what makes it a WEST entry
    // (`leaf_system::for_entry`, phase-445 W5). No entry table either: the
    // claim is what makes it an entry (issue 1289).
    write(
        &z.join("Cargo.toml"),
        "[package]\nname = \"zephyr_entry\"\nversion = \"0.0.0\"\n",
    );

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(
        plans[0].driver,
        Driver::Cargo,
        "a west app's CMakeLists is its framework's, not evidence the graph \
         crosses languages"
    );
}

#[test]
fn an_unsynced_workspace_is_refused_before_anything_is_generated() {
    // RFC-0065 D2 — a missing prerequisite fails at stage 3, naming the command
    // that fixes it, rather than mid-compile.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    std::fs::remove_dir_all(tmp.path().join("build/nros")).unwrap();
    let e = plan_builds(&args(tmp.path(), &["linux"])).expect_err("must refuse");
    let msg = format!("{e:#}");
    assert!(
        msg.contains("nros configure"),
        "names the exact command: {msg}"
    );
    assert!(msg.contains("nothing was built"), "{msg}");
}

#[test]
fn an_unknown_board_lists_the_boards_that_exist() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let sys = tmp.path().join("src/demo_bringup/system.toml");
    let text = std::fs::read_to_string(&sys).unwrap();
    write(
        &sys,
        &text.replace("board = \"linux\"", "board = \"linux-x86_64\""),
    );
    let e = plan_builds(&args(tmp.path(), &["linux"])).expect_err("must reject");
    let msg = format!("{e:#}");
    assert!(msg.contains("matches no board"), "{msg}");
    assert!(msg.contains("linux"), "lists the real ones: {msg}");
}

#[test]
fn several_images_can_be_built_in_one_invocation() {
    // phase-383 F10 — `cargo build -p linux_entry -p peer_entry` is
    // nano-ros-rt-eval's actual `just build`.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr", "linux"])).expect("resolves");
    assert_eq!(plans.len(), 2);
}

#[test]
fn a_cargo_only_member_does_not_break_discovery() {
    // phase-383 F4 — src/helper has a Cargo.toml and no package.xml. Before the
    // union it was dropped, and a generated root missing it fails on an
    // unresolved path dep pointing at a file the user never edited.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let members = nros_cli_core::builder::discover::cargo_members_or_walk(tmp.path());
    let found =
        nros_cli_core::builder::discover::discover(tmp.path(), &members).expect("discovers");
    let names: Vec<&str> = found.packages.iter().map(|p| p.name.as_str()).collect();
    assert!(
        names.contains(&"helper"),
        "cargo-only member survives: {names:?}"
    );
    assert!(names.contains(&"talker_pkg"), "{names:?}");
}

/// A RELATIVE `--workspace` is an ordinary invocation and must plan.
///
/// phase-383 W9.b. The fixture driver cd's into the workspace and passes
/// `--workspace .`; every generated file computes paths relative to this root,
/// and `relative_or_err` needs two absolute paths. A relative root therefore
/// failed with "cannot express /abs/packages/api/nros relative to
/// ./build/posix-zenoh/linux_entry" — an error naming the wrong path as the
/// problem, one layer below the cause.
#[test]
fn a_relative_workspace_root_plans_the_same_as_an_absolute_one() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let abs = plan_builds(&args(tmp.path(), &["linux"])).expect("absolute root plans");

    let prev = std::env::current_dir().expect("cwd");
    std::env::set_current_dir(tmp.path()).expect("cd into the workspace");
    let rel = plan_builds(&args(Path::new("."), &["linux"]));
    std::env::set_current_dir(prev).expect("cd back");

    let rel = rel.expect("a relative root plans too");
    assert_eq!(rel.len(), abs.len());
    assert_eq!(rel[0].qualified, abs[0].qualified);
    assert_eq!(rel[0].board, abs[0].board);
}

/// A HAND-WRITTEN cargo entry is built as its own root, with the image's
/// settings file.
///
/// A materialised entry (`nros materialize`, RFC-0065 D5) is the lasting case,
/// and so was `examples/workspaces/rust/src/esp32_entry` until phase-445 W5
/// generated it. With no workspace root to `-p` into (RFC-0098 D9) the build
/// names its manifest.
#[test]
fn a_hand_written_entry_is_built_through_its_own_manifest_and_the_image_settings() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let hand = tmp.path().join("src/linux_entry");
    write(
        &hand.join("Cargo.toml"),
        "[package]\nname = \"linux_entry\"\nversion = \"0.0.0\"\n",
    );
    write(&hand.join("src/main.rs"), "fn main() {}\n");
    // A lock the user already has. With none, the builder must create one
    // (a locked build cannot); with one, it is theirs and is left alone.
    write(&hand.join("Cargo.lock"), "version = 4\n");

    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    let hand_off = plans[0].handoff.as_ref().expect("handoff");
    let shown = hand_off.display();
    assert!(
        shown.contains("--manifest-path src/linux_entry/Cargo.toml"),
        "{shown}"
    );
    assert!(
        shown.contains("--config build/posix-zenoh/linux_entry/nros-cargo.toml"),
        "{shown}"
    );
    assert!(
        plans[0].configure.is_none(),
        "a hand-written entry's lock is the user's; nothing re-resolves it"
    );
}

/// A cmake root separates BOARDS, not just platforms.
///
/// phase-383 W10.a. `examples/workspaces/c` declares `freertos`
/// (mps2-an385-freertos, cross arm-none-eabi) and `freertos_posix`
/// (freertos-posix, host cc) on the same platform token. A platform-only
/// coordinate put both in `build/freertos-zenoh/`, and CMake pins the compiler
/// at the first configure and will not swap it on reconfigure — issue 0391's
/// subject, whose symptom is a host-cc-poisoned cache that survives until
/// someone wipes the directory.
#[test]
fn two_boards_on_one_platform_get_separate_cmake_roots() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    // A C package makes the graph cmake-driven.
    write(&tmp.path().join("src/talker_pkg/CMakeLists.txt"), "# c\n");
    let sys = concat!(
        "[system]\n",
        "name = \"demo\"\n",
        "rmw = \"zenoh\"\n",
        "domain_id = 0\n\n",
        "[image_defaults]\n",
        "rmw = \"zenoh\"\n\n",
        "[image.a]\n",
        "board = \"mps2-an385-freertos\"\n\n",
        "[image.b]\n",
        "board = \"freertos-posix\"\n",
    );
    write(&tmp.path().join("src/demo_bringup/system.toml"), sys);

    let a = plan_builds(&args(tmp.path(), &["a"])).expect("a plans");
    let b = plan_builds(&args(tmp.path(), &["b"])).expect("b plans");
    let (a, b) = (
        a[0].handoff.as_ref().unwrap().display(),
        b[0].handoff.as_ref().unwrap().display(),
    );
    assert_ne!(
        a, b,
        "two boards on one platform must not share a cmake build dir"
    );
}

// ─── the two-tree case ───────────────────────────────────────────────────────
//
// RFC-0085 D1 puts the user's workspace outside BOTH the nano-ros checkout and
// the west workspace. Every test above already builds its workspace in a temp
// dir, so the workspace-vs-checkout half has been covered all along — what was
// never asserted is the other two links: that a Zephyr named from a THIRD tree
// reaches the plan, and that a missing framework is a named error rather than a
// silent wrong answer.
//
// A real build in a moved tree is NOT a test: compiling at test time is banned
// (AGENTS.md Testing), and it would need a Zephyr and ~20 minutes. That tier is
// `scripts/dev/two-tree-check.sh`, run by hand, with its transcript in
// RFC-0085.

/// A Zephyr in a third tree reaches the plan, and nothing about it is guessed.
#[test]
fn the_zephyr_workspace_can_live_in_a_third_tree() {
    let ws = tempfile::tempdir().unwrap();
    let zephyr_ws = tempfile::tempdir().unwrap();
    fixture(ws.path());
    // A workspace is "a directory containing zephyr/". Making it real rather
    // than passing a bare path is the point: the resolver checks, so a test
    // that skipped this would pass on a path that cannot build.
    std::fs::create_dir_all(zephyr_ws.path().join("zephyr")).unwrap();
    // The image is Rust, so the build preflight also asks for the
    // zephyr-lang-rust module the west manifest fetches (issue 2358).
    let lang_rust = zephyr_ws.path().join("modules/lang/rust");
    std::fs::create_dir_all(&lang_rust).unwrap();
    std::fs::write(lang_rust.join("Kconfig"), "").unwrap();

    let mut a = args(ws.path(), &["zephyr"]);
    a.zephyr_workspace = Some(zephyr_ws.path().to_path_buf());
    let plans = plan_builds(&a).expect("resolves");

    let hand = plans[0].handoff.as_ref().expect("a west handoff");
    let line = hand.display();
    // Three trees, three roles, none of them each other.
    assert!(
        line.contains(&format!(
            "ZEPHYR_BASE={}",
            zephyr_ws.path().join("zephyr").display()
        )),
        "the Zephyr comes from the third tree: {line}"
    );
    assert!(
        line.contains(&ws.path().display().to_string()),
        "the application comes from the user's workspace: {line}"
    );
    assert!(
        !line.contains(&repo_root().join("examples").display().to_string()),
        "nothing is reached from inside the nano-ros checkout: {line}"
    );
}

/// With no Zephyr anywhere, the plan still resolves — and the failure is
/// deferred to exec, where it names what to do.
///
/// `--dry-run` must be answerable on a machine with no Zephyr at all, because
/// the message it prints is the command the user is being told to run. A plan
/// that refused here would withhold exactly that.
#[test]
fn a_plan_is_answerable_with_no_zephyr_on_the_machine() {
    let ws = tempfile::tempdir().unwrap();
    fixture(ws.path());

    let mut a = args(ws.path(), &["zephyr"]);
    a.zephyr_workspace = Some(ws.path().join("nowhere"));
    let plans = plan_builds(&a).expect("a plan is still an answer");
    assert_eq!(plans[0].driver, Driver::West);
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    assert!(line.contains("west build -b"), "{line}");
}

/// Without the framework the build stops and NAMES how to supply it.
///
/// In one checkout the autodetect walk finds `packages/boards` by accident of
/// layout. A genuinely separate tree has no such luck, so this is the first
/// thing a two-tree user hits — and a message that merely said "no board
/// matched" would send them to their own `system.toml` instead.
///
/// RFC-0103 D6 (amended 2026-10-12): the binary's own SDK root is the last
/// rung, so a binary built inside a checkout — this test binary is one —
/// legitimately answers with that checkout. The refusal is reachable only from
/// a binary with no root of its own; this asserts the message when it is
/// reached and the own-root answer when it is not, and never the retired
/// `$NROS_REPO_DIR`.
#[test]
fn a_missing_framework_names_how_to_supply_it() {
    let ws = tempfile::tempdir().unwrap();
    fixture(ws.path());

    let mut a = args(ws.path(), &["zephyr"]);
    a.nano_ros_path = None;
    match plan_builds(&a) {
        Err(e) => {
            let err = e.to_string();
            assert!(
                nros_launcher::checkout::own_sdk_root().is_none(),
                "the binary has its own SDK root, yet the plan refused: {err}"
            );
            assert!(err.contains("--nano-ros-path"), "{err}");
            assert!(!err.contains("NROS_REPO_DIR"), "{err}");
        }
        Ok(_) => assert!(
            nros_launcher::checkout::own_sdk_root().is_some(),
            "no framework and no SDK root of the binary's own, yet the plan resolved"
        ),
    }
}

// ---- phase-420 W7 — the selection verbs, end to end (RFC-0087 D7) --------

/// Two extra packages on top of [`fixture`]: `app_pkg` depending on
/// `talker_pkg`, and an unrelated `other_pkg`. The closure of `app_pkg` is
/// therefore `{app_pkg, talker_pkg}` — everything else in the workspace is
/// outside it, which is what "and nothing more" is measured against.
fn selection_fixture(dir: &Path) {
    fixture(dir);
    write(
        &dir.join("src/app_pkg/package.xml"),
        &pkg_xml_needing("app_pkg", &["talker_pkg"]),
    );
    write(
        &dir.join("src/app_pkg/Cargo.toml"),
        "[package]\nname = \"app_pkg\"\nversion = \"0.0.0\"\n",
    );
    write(
        &dir.join("src/other_pkg/package.xml"),
        &pkg_xml("other_pkg"),
    );
    write(
        &dir.join("src/other_pkg/Cargo.toml"),
        "[package]\nname = \"other_pkg\"\nversion = \"0.0.0\"\n",
    );
}

/// `--packages-up-to` on the CARGO driver: it resolves, and it writes no
/// workspace root.
///
/// There used to be a generated root whose member list the selection narrowed.
/// Since RFC-0098 D9 there is none — a cargo image's build is exactly the entry
/// and its dependency closure, so a package outside it was never going to be
/// compiled, selected or not. The selection's remaining work on this driver is
/// the validation (see `an_incomplete_selection_is_refused_before_a_root_is_written`);
/// the narrowing that still means something is the cmake root's, tested below.
#[test]
fn up_to_on_the_cargo_driver_resolves_and_writes_no_root() {
    let tmp = tempfile::tempdir().unwrap();
    selection_fixture(tmp.path());

    let plans =
        plan_builds(&selected_args(tmp.path(), &["linux"], &[], &["app_pkg"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::Cargo);
    assert!(!tmp.path().join("Cargo.toml").exists());
}

/// The same narrowing, seen by the OTHER driver. cmake's root is the one place
/// where being listed and being built are the same thing, so this is where the
/// selection has to hold if it holds anywhere.
#[test]
fn a_selection_narrows_the_generated_cmake_root() {
    let tmp = tempfile::tempdir().unwrap();
    selection_fixture(tmp.path());
    // Cross languages so cmake wins (RFC-0024 §6.3).
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    write(
        &tmp.path().join("src/other_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );

    let plans =
        plan_builds(&selected_args(tmp.path(), &["linux"], &[], &["app_pkg"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake);

    let body = std::fs::read_to_string(
        tmp.path()
            .join("build/posix-zenoh-linux-demo_bringup-linux/CMakeLists.txt"),
    )
    .unwrap();
    assert!(body.contains("talker_pkg"), "{body}");
    assert!(
        !body.contains("other_pkg"),
        "a package outside the closure must not be a subdirectory of the \
         generated root: {body}"
    );
}

/// A select of one leaf package resolves on the cargo driver too, and — like
/// every cargo build since RFC-0098 D9 — writes no workspace root.
#[test]
fn select_of_one_leaf_package_resolves_and_writes_no_root() {
    let tmp = tempfile::tempdir().unwrap();
    selection_fixture(tmp.path());

    plan_builds(&selected_args(tmp.path(), &["linux"], &["talker_pkg"], &[])).expect("resolves");
    assert!(!tmp.path().join("Cargo.toml").exists());
}

/// The images a workspace declares are a property of the WORKSPACE, not of the
/// selection. A narrowing that excludes the bringup package must still resolve
/// the image it declared — otherwise `--packages-select` would answer with
/// "this workspace declares no `[image.*]`", an error about the wrong thing.
#[test]
fn a_selection_that_excludes_the_bringup_still_resolves_its_image() {
    let tmp = tempfile::tempdir().unwrap();
    selection_fixture(tmp.path());

    let plans = plan_builds(&selected_args(tmp.path(), &["linux"], &["talker_pkg"], &[]))
        .expect("the image is declared by the workspace, not by the selection");
    assert_eq!(plans[0].qualified, "demo_bringup:linux");
}

/// An incomplete `--packages-select` is refused BEFORE anything is generated.
///
/// The decision this wave made and colcon's does not survive: colcon lets this
/// through because the dropped dependency is in the install prefix. There is no
/// install prefix here (RFC-0087 D8), so the package would simply be missing
/// from the root about to be written.
#[test]
fn an_incomplete_selection_is_refused_before_a_root_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    selection_fixture(tmp.path());

    let e = plan_builds(&selected_args(tmp.path(), &["linux"], &["app_pkg"], &[]))
        .expect_err("app_pkg needs talker_pkg");
    let msg = format!("{e:#}");
    assert!(msg.contains("app_pkg needs talker_pkg"), "{msg}");
    assert!(
        msg.contains("--packages-up-to app_pkg"),
        "offers the fix: {msg}"
    );
    assert!(
        !tmp.path().join("Cargo.toml").exists(),
        "nothing may be generated for a selection that cannot build"
    );
}

/// Issue 1582 — a second bringup declaring the SAME generated image id.
///
/// `realtime-rust` had exactly this: `demo_bringup` and `derived_bringup` both
/// declared `[image.zephyr]`, both generated `build/zephyr-zenoh/zephyr_entry/`
/// — which on the west road IS the application — and whichever built last
/// decided what both images contained. The refusal is workspace-wide: building
/// the unrelated `linux` image refuses too, because a build of either twin
/// overwrites the other whether or not anyone asked for it.
fn second_bringup(dir: &Path, image_id: &str) {
    write(
        &dir.join("src/derived_bringup/package.xml"),
        &pkg_xml("derived_bringup"),
    );
    write(
        &dir.join("src/derived_bringup/system.toml"),
        &format!(
            "[system]\nname = \"derived\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image_defaults]\nrmw = \"zenoh\"\n\n\
             [image.{image_id}]\nboard = \"zephyr\"\n"
        ),
    );
}

#[test]
fn two_bringups_generating_one_image_id_are_refused_before_anything_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    second_bringup(tmp.path(), "zephyr");
    for want in ["demo_bringup:zephyr", "derived_bringup:zephyr", "linux"] {
        let e = plan_builds(&args(tmp.path(), &[want])).expect_err("must refuse");
        let msg = format!("{e:#}");
        assert!(msg.contains("GENERATE the same output"), "{want}: {msg}");
        assert!(
            msg.contains("build/zephyr-zenoh/zephyr_entry"),
            "{want}: {msg}"
        );
        assert!(
            msg.contains("demo_bringup:zephyr") && msg.contains("derived_bringup:zephyr"),
            "{want}: names both claimants: {msg}"
        );
    }
    assert!(
        !tmp.path().join("build/zephyr-zenoh").exists(),
        "refused BEFORE generation, so neither twin wrote anything"
    );
}

#[test]
fn a_distinct_image_id_in_the_second_bringup_builds() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    second_bringup(tmp.path(), "zephyr_derived");
    let plans = plan_builds(&args(tmp.path(), &["zephyr_derived"])).expect("resolves");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].driver, Driver::West);
}

/// Every file under `dir`: its bytes and its mtime. A rewrite with identical
/// bytes still moves the mtime, and the mtime is what ninja reads (issue 1707).
type Snapshot = std::collections::BTreeMap<std::path::PathBuf, (Vec<u8>, std::time::SystemTime)>;

fn tree_snapshot(dir: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let ft = e.file_type().unwrap();
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                let modified = e.metadata().unwrap().modified().unwrap();
                out.insert(p.clone(), (std::fs::read(&p).unwrap(), modified));
            }
        }
    }
    out
}

/// Issue 1716 — `nros image-facts` is a QUERY and writes nothing.
///
/// It planned through `plan_builds`, whose stage 4 regenerates every image's
/// generated files — measured as the 1707 defect, where the query, running
/// inside a Zephyr configure, rewrote the west application that configure had
/// just read. The workspace here is PLANNED first (so every generated file
/// exists), then one generated file is made stale the way a declaration edit
/// makes it stale: the query must leave it stale, and leave every other file's
/// bytes and mtime alone, across two runs. Against the old query the stale
/// `main.rs` came back regenerated.
#[test]
fn image_facts_writes_nothing() {
    assert!(
        nros_cli_core::orchestration::model_location::launch_resolver_bin().is_some(),
        "nros-launch-resolve not found — run `just setup-launch-resolve`, or point \
         $NROS_LAUNCH_RESOLVE at one. Without it no entry is generated, so a query \
         that regenerated entries would pass this test vacuously."
    );
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    fixture(ws);
    write(
        &ws.join("src/demo_bringup/launch/system.launch.xml"),
        "<launch>\n  <node pkg=\"talker_pkg\" exec=\"talker\" name=\"talker\"/>\n</launch>\n",
    );
    let mut every = args(ws, &[]);
    every.all = true;
    let planned = plan_builds(&every).expect("the workspace plans");

    let main_rs = ws.join("build/posix-zenoh/linux_entry/src/main.rs");
    assert!(
        main_rs.is_file(),
        "planning generated no entry at {} — the precondition this test needs",
        main_rs.display()
    );
    std::fs::write(
        &main_rs,
        "// stale: the declaration moved since the last build\n",
    )
    .unwrap();
    let before = tree_snapshot(ws);

    for _ in 0..2 {
        pin_policy();
        nros_cli_core::cmd::image_facts::run(nros_cli_core::cmd::image_facts::Args {
            image: None,
            workspace: Some(ws.join("src/demo_bringup")),
            nano_ros_path: Some(repo_root()),
            cmake: true,
            for_entry: Some("linux_entry".to_string()),
            if_present: false,
            all: false,
            json: false,
        })
        .expect("the query answers");
    }

    let after = tree_snapshot(ws);
    let changed: Vec<String> = before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|p| before.get(*p) != after.get(*p))
        .map(|p| p.strip_prefix(ws).unwrap_or(p).display().to_string())
        .collect();
    assert!(
        changed.is_empty(),
        "`nros dev image facts` wrote to the workspace it was asked about (issue 1716): {changed:?}"
    );

    // The query still answers what the build plans: same images, same facts.
    let queried = nros_cli_core::cmd::build::plan_query(&every).expect("the query plans");
    let facts = |p: &nros_cli_core::cmd::build::ResolvedBuild| {
        (
            p.qualified.clone(),
            p.board.clone(),
            p.platform.clone(),
            p.driver,
            p.rmw.clone(),
            p.entry_package.clone(),
            p.target.clone(),
            p.profile.clone(),
        )
    };
    assert_eq!(
        queried.iter().map(facts).collect::<Vec<_>>(),
        planned.iter().map(facts).collect::<Vec<_>>()
    );
    assert!(
        queried
            .iter()
            .all(|p| p.handoff.is_none() && p.configure.is_none())
    );
    assert!(
        tree_snapshot(ws) == after,
        "plan_query wrote to the workspace"
    );
}

// ── phase-517 W6 — `--board`, and where each road's artifact lands ──────

/// `--board` names an image: the plan is exactly the plan for that image.
#[test]
fn board_selects_the_one_image_on_that_board() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let mut a = args(tmp.path(), &[]);
    a.board = Some("Zephyr".into());
    let plans = plan_builds(&a).expect("one image on that board");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].qualified, "demo_bringup:zephyr");
    assert_eq!(plans[0].driver, Driver::West);

    // No image on the board: refused, listing each image with its board.
    a.board = Some("mps2-an385-freertos".into());
    let e = format!("{:#}", plan_builds(&a).expect_err("no image"));
    assert!(e.contains("demo_bringup:linux — board `linux`"), "{e}");

    // With an image argument: refused rather than guessed.
    let mut b = args(tmp.path(), &["linux"]);
    b.board = Some("zephyr".into());
    let e = format!("{:#}", plan_builds(&b).expect_err("both"));
    assert!(e.contains("not both"), "{e}");
}

/// The west artifact's dir is the `-d` the handoff passes — the image's own,
/// or the caller's when it names one.
#[test]
fn a_west_plan_records_the_build_dir_its_handoff_names() {
    use nros_cli_core::cmd::build_next::BuildOutput;
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let plans = plan_builds(&args(tmp.path(), &["zephyr"])).expect("resolves");
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    assert_eq!(
        plans[0].output,
        Some(BuildOutput::West {
            build_dir: Some(root.join("build/zephyr-zenoh/demo_bringup__zephyr_west")),
            programs: Vec::new(),
        })
    );
    let mut a = args(tmp.path(), &["zephyr"]);
    a.native_args = vec!["-d".into(), "/elsewhere/bld".into()];
    let plans = plan_builds(&a).expect("resolves");
    assert_eq!(
        plans[0].output,
        Some(BuildOutput::West {
            build_dir: Some("/elsewhere/bld".into()),
            programs: Vec::new(),
        })
    );
}

/// The cmake artifact is the generated entry, at the top of the binary dir
/// the handoff builds; the cargo one is under the target dir the settings file
/// names, in cargo's `<profile>` layout.
#[test]
fn cmake_and_cargo_plans_record_where_their_handoff_builds() {
    use nros_cli_core::cmd::build_next::BuildOutput;
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let plans = plan_builds(&args(tmp.path(), &["linux"])).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake);
    assert!(
        plans[0]
            .handoff
            .as_ref()
            .unwrap()
            .display()
            .contains("--build build/posix-zenoh-linux-demo_bringup-linux/cmake")
    );
    assert_eq!(
        plans[0].output,
        Some(BuildOutput::CMake {
            build_dir: root.join("build/posix-zenoh-linux-demo_bringup-linux/cmake"),
            executable: Some("linux_entry".into()),
            owned_entry: None,
        })
    );

    let tmp2 = tempfile::tempdir().unwrap();
    fixture(tmp2.path());
    let root2 = std::fs::canonicalize(tmp2.path()).unwrap();
    let mut a = args(tmp2.path(), &["linux"]);
    a.native_args = vec!["--release".into()];
    let plans = plan_builds(&a).expect("resolves");
    match &plans[0].output {
        Some(BuildOutput::Cargo {
            target_dir,
            triple,
            profile_dir,
            ..
        }) => {
            assert_eq!(
                target_dir,
                &root2.join("build/posix-zenoh/linux_entry/target")
            );
            assert_eq!(triple, &None, "a host board pins no triple");
            assert_eq!(profile_dir, "release");
        }
        other => panic!("{other:?}"),
    }
}

/// phase-530 W2 -- a Zephyr LEAF that declares several images (one per RMW)
/// builds the one `nros build` was asked for. The module hook selects a leaf's
/// image with `-DNROS_IMAGE`; without it the hook rendered the leaf's DEFAULT
/// image (zenoh) on top of the asked image's `prj-xrce.conf`, so the xrce
/// image was configured and sized as the zenoh one.
#[test]
fn a_multi_image_zephyr_leaf_names_the_image_to_the_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let leaf = tmp.path().join("talker");
    std::fs::create_dir_all(leaf.join("src")).unwrap();
    std::fs::write(
        leaf.join("CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.20)\nfind_package(Zephyr REQUIRED)\n\
         project(talker LANGUAGES CXX)\n",
    )
    .unwrap();
    std::fs::write(
        leaf.join("package.xml"),
        "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>talker</name>\
         <version>0.0.0</version><description>t</description>\
         <maintainer email=\"a@b.c\">a</maintainer><license>MIT</license>\
         <export><build_type>nros_cmake</build_type></export></package>\n",
    )
    .unwrap();
    for f in ["prj-zenoh.conf", "prj-xrce.conf"] {
        std::fs::write(leaf.join(f), "").unwrap();
    }
    std::fs::write(
        leaf.join("system.toml"),
        "[system]\nname = \"talker\"\nrmw = \"zenoh\"\ndomain_id = 0\ndefault_images = [\"zephyr_zenoh\"]\n\n\
         [[component]]\npkg = \"talker\"\nclass = \"talker::Talker\"\nname = \"talker\"\n\
         entities = \"defaults\"\n\n\
         [image.zephyr_zenoh]\nboard = \"zephyr\"\nrmw = \"zenoh\"\nos_config = [\"prj-zenoh.conf\"]\n\n\
         [image.zephyr_xrce]\nboard = \"zephyr\"\nrmw = \"xrce\"\nos_config = [\"prj-xrce.conf\"]\n",
    )
    .unwrap();
    std::fs::create_dir_all(leaf.join("build/nros")).unwrap();
    let plans = plan_builds(&args(&leaf, &["zephyr_xrce"])).expect("resolves");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].driver, Driver::West);
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (_, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    assert!(
        cmake_zone.contains("-DNROS_IMAGE=zephyr_xrce"),
        "the hook must be told which image: {line}"
    );
}

/// RFC-0117 D7/D8 — each road hands the caller's arguments to its own tool,
/// in source order: the cmake road's configure carries `--cmake-args=` then
/// `--`; the west road keeps west's own options before its `--` and sends
/// `--cmake-args=` and a CMake `-D` after it; the cargo road's command carries
/// `--cargo-args=` then `--`.
#[test]
fn each_road_hands_the_callers_arguments_to_its_own_tool_in_order() {
    // The cmake road.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    write(
        &tmp.path().join("src/talker_pkg/CMakeLists.txt"),
        "# c pkg\n",
    );
    let mut a = args(tmp.path(), &["linux"]);
    a.cmake_args = vec!["-DFROM_FLAG=1".into()];
    a.native_args = vec!["-DFROM_DASHDASH=2".into()];
    let plans = plan_builds(&a).expect("resolves");
    assert_eq!(plans[0].driver, Driver::CMake);
    let cfg = plans[0].configure.as_ref().expect("configure").display();
    let (f, d) = (cfg.find("-DFROM_FLAG=1"), cfg.find("-DFROM_DASHDASH=2"));
    assert!(
        matches!((f, d), (Some(f), Some(d)) if f < d),
        "`--cmake-args=` then `--`: {cfg}"
    );

    // The west road.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let mut a = args(tmp.path(), &["zephyr"]);
    a.cmake_args = vec!["-DFROM_FLAG=1".into()];
    a.native_args = vec!["-t".into(), "run".into(), "-DFROM_DASHDASH=2".into()];
    let plans = plan_builds(&a).expect("resolves");
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (west_zone, cmake_zone) = line.split_once(" -- ").expect("a cmake zone");
    assert!(
        west_zone.contains("-t run"),
        "west's own option stays west's: {line}"
    );
    assert!(
        cmake_zone.contains("-DFROM_FLAG=1") && cmake_zone.contains("-DFROM_DASHDASH=2"),
        "both CMake arguments reach CMake: {line}"
    );
    assert!(!west_zone.contains("-DFROM_"), "{line}");

    // The cargo road.
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path());
    let mut a = args(tmp.path(), &["linux"]);
    a.cargo_args = vec!["--timings".into()];
    a.native_args = vec!["--locked".into()];
    let plans = plan_builds(&a).expect("resolves");
    assert_eq!(plans[0].driver, Driver::Cargo);
    let line = plans[0].handoff.as_ref().expect("handoff").display();
    let (t, l) = (line.find("--timings"), line.rfind("--locked"));
    assert!(
        matches!((t, l), (Some(t), Some(l)) if t < l),
        "`--cargo-args=` then `--`: {line}"
    );
}

/// #7439 -- a stock C++ package with its own `main()` and no launch file. No
/// model describes the image, so the generated root itself has to state that it
/// serves the parameter services: with nothing stated, the XRCE backend kept
/// its 4 service slots for a node whose 6 parameter services need more.
///
/// An image that turns every service family off states nothing, as before: its
/// program may still register one itself, so silence is not a zero.
#[test]
fn a_host_image_with_its_own_main_is_sized_for_the_parameter_services() {
    let root_for = |defaults: &str| {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        write(&ws.join("src/app/package.xml"), &pkg_xml("app"));
        write(
            &ws.join("src/app/CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.22)\nproject(app)\n\
             add_executable(app src/main.cpp)\n",
        );
        write(
            &ws.join("src/app_bringup/package.xml"),
            &pkg_xml("app_bringup"),
        );
        write(
            &ws.join("src/app_bringup/system.toml"),
            &format!(
                "[system]\nname = \"app\"\nrmw = \"xrce\"\ndomain_id = 0\n{defaults}\n\
                 [image.linux]\nboard = \"linux\"\nentry = \"app\"\n"
            ),
        );
        std::fs::create_dir_all(ws.join("build/nros")).unwrap();
        plan_builds(&args(ws, &["linux"])).expect("the image plans");
        std::fs::read_to_string(ws.join("build/posix-xrce-linux-app_bringup-linux/CMakeLists.txt"))
            .expect("a generated root")
    };

    let stock = root_for("");
    let at = stock
        .find("nros_record_owned_declared_facts(")
        .unwrap_or_else(|| panic!("the root states no service family:\n{stock}"));
    assert!(
        at < stock
            .find("nano_ros_workspace(")
            .expect("the workspace call"),
        "the statement must precede every reader:\n{stock}"
    );
    assert!(
        !stock.contains("nros_sizing_descriptor_retire(ENTRY app)"),
        "the descriptor it writes must not be retired:\n{stock}"
    );

    let bare = root_for("node_interfaces = \"none\"\n");
    assert!(
        !bare.contains("nros_record_owned_declared_facts("),
        "{bare}"
    );
}
