//! Issue 2405 (and 2435) -- a HAND-WRITTEN C west application gets the seeds
//! `nros configure` writes, and its configure holds to them.
//!
//! Two west fixtures (`scripts/build/west-fixtures.sh`) configure
//! `src/zephyr_entry`, an `[image.zephyr] entry = "zephyr_entry"` application,
//! from a clean build dir: `west_hand_written_c_entry` by raw `west build`, and
//! `west_hand_written_c_entry_nros_build` by `nros build` (issue 2436). The module hook
//! runs `nros configure`, which writes the image's two seeds under the
//! workspace's `build/demo_bringup__zephyr/`; the configure copies each seed
//! VERBATIM into the fragment its readers read, and its producers must land
//! on the same bytes (`cmake/NanoRosPromise.cmake`).
//!
//! So each fragment equals its seed. That holds whether or not the image's
//! sizes derive, which is why this asserts the files rather than the
//! configure's exit: a missing seed is only a WARNING when nothing derives,
//! and this image's closure (all of `std_msgs`) derives no message sizes.
//! Before the fixes it failed both ways: no message-bound seed for a
//! hand-written entry (2405), none at all from a clean build dir whose probe
//! sidecar survived (2435), and an entity inventory composed without the
//! workspace when the entry spelled its bringup relative to itself (2435).

use std::path::Path;

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{} must exist: {e}", path.display()))
}

fn assert_held(build_dir: &Path, seed: &Path, fragment: &str, what: &str) {
    let configured = build_dir.join("nros").join(fragment);
    assert_eq!(
        read(seed),
        read(&configured),
        "{what}: the configure's `{}` differs from the seed `{}` `nros configure` wrote",
        configured.display(),
        seed.display()
    );
}

fn assert_configures_from_seeds(row: &str) -> nros_tests::TestResult<()> {
    let cache = nros_tests::fixtures::require_west_fixture(row, "CMakeCache.txt")?;
    let build_dir = cache.parent().expect("west fixture build dir");
    let resolved = nros_tests::project_root()
        .join("packages/testing/nros-tests/fixtures/west_hand_written_c_entry")
        .join("build/demo_bringup__zephyr");
    assert_held(
        build_dir,
        &resolved.join("resolved-message-bounds.cmake"),
        "message_bound_knobs.cmake",
        "message-bound sizes (issue 2405)",
    );
    assert_held(
        build_dir,
        &resolved.join("resolved.cmake"),
        "entity_inventory.cmake",
        "entity inventory (issue 2435)",
    );
    Ok(())
}

/// The raw `west build` road, which states the image with `-D` itself.
#[test]
fn a_hand_written_west_entry_configures_from_its_seeds() -> nros_tests::TestResult<()> {
    assert_configures_from_seeds("west_hand_written_c_entry")
}

/// Issue 2436 -- the `nros build demo_bringup:zephyr` road. The entry's
/// CMakeLists names no image, so this configure reads the seeds only if
/// `nros build` stated the image; a guest reads none.
#[test]
fn nros_build_states_a_hand_written_west_entry_as_its_image() -> nros_tests::TestResult<()> {
    assert_configures_from_seeds("west_hand_written_c_entry_nros_build")
}

/// Issue 2861 -- an OWNED west entry that names no DEPLOY/BOARD and depends on
/// a workspace Zephyr module configures through `nros build`: it deploys where
/// a generated app's entry does, and the module joins `ZEPHYR_EXTRA_MODULES`
/// (its Kconfig symbol, set in the entry's prj.conf, is in `.config`). Before
/// the fix the configure stopped on an empty board key, and with the symbol
/// set, on "undefined symbol DEMO_SUPPORT".
#[test]
fn an_owned_west_entry_gets_its_deploy_and_workspace_modules() -> nros_tests::TestResult<()> {
    let cache = nros_tests::fixtures::require_west_fixture(
        "west_owned_entry_workspace_module",
        "CMakeCache.txt",
    )?;
    let build_dir = cache.parent().expect("west fixture build dir");
    let modules = read(&cache)
        .lines()
        .find_map(|l| l.strip_prefix("ZEPHYR_EXTRA_MODULES:").map(str::to_string))
        .expect("ZEPHYR_EXTRA_MODULES is cached");
    assert!(
        modules.contains("src/support_pkg"),
        "the entry's workspace module is not among the extra modules: {modules}"
    );
    let config = read(&build_dir.join("zephyr/.config"));
    assert!(
        config.lines().any(|l| l == "CONFIG_DEMO_SUPPORT=y"),
        "support_pkg's Kconfig symbol did not reach .config"
    );
    Ok(())
}

/// Issue 2876 -- the same owned entry depends on `demo_msgs`, a workspace
/// message package, and its CMakeLists sets no `NROS_INTERFACE_SEARCH_PATH`:
/// `nros build` puts the workspace's `src/` on it, first, as a generated app
/// does, so `find_package(demo_msgs)` resolves (the fixture's `build.ninja`
/// exists only if the configure got that far). Before the fix the cache held
/// no such entry and the configure stopped on `demo_msgs`.
#[test]
fn an_owned_west_entry_gets_the_workspace_interface_search_path() -> nros_tests::TestResult<()> {
    let row = "west_owned_entry_workspace_module";
    let cache = nros_tests::fixtures::require_west_fixture(row, "CMakeCache.txt")?;
    let search = read(&cache)
        .lines()
        .find_map(|l| {
            l.strip_prefix("NROS_INTERFACE_SEARCH_PATH:")
                .and_then(|r| r.split_once('='))
                .map(|(_, v)| v.to_string())
        })
        .expect("NROS_INTERFACE_SEARCH_PATH is cached");
    let ws_src = nros_tests::project_root()
        .join("packages/testing/nros-tests/fixtures")
        .join(row)
        .join("src");
    let ws_src = std::fs::canonicalize(&ws_src).unwrap_or(ws_src);
    assert_eq!(
        search.split(';').next().map(std::path::PathBuf::from),
        Some(ws_src),
        "the workspace's src/ is not first on the search path: {search}"
    );
    let entry = read(
        &nros_tests::project_root()
            .join("packages/testing/nros-tests/fixtures")
            .join(row)
            .join("src/zephyr_entry/CMakeLists.txt"),
    );
    assert!(
        !entry.contains("set(NROS_INTERFACE_SEARCH_PATH"),
        "the fixture must not set the search path itself"
    );
    Ok(())
}

/// Issue 2862 -- an OWNED C west entry with no model is sized by the census of
/// its own program, as the cmake road's owned entry is (issue 2433): the
/// configure's entity inventory is the census's (1 publisher, 1 timer), its
/// descriptor is the one named to cargo, and its message bounds are seeded.
fn assert_census_sized(row: &str, bringup_rel: &str) -> nros_tests::TestResult<()> {
    let cache = nros_tests::fixtures::require_west_fixture(row, "CMakeCache.txt")?;
    let build_dir = cache.parent().expect("west fixture build dir");
    let inventory = read(&build_dir.join("nros/entity_inventory.cmake"));
    for want in [
        "set(NROS_ENTITY_INVENTORY_STATUS \"derived\")",
        "set(NROS_ENTITY_COUNT_PUBLISHER 1)",
        "set(NROS_ENTITY_COUNT_TIMER 1)",
    ] {
        assert!(
            inventory.lines().any(|l| l == want),
            "{row}: the entity inventory is not the census's ({want} missing)"
        );
    }
    assert_eq!(
        read(&build_dir.join("nros/sizing/zephyr_c_talker.toml")),
        read(&build_dir.join("nros/sizing/west-cargo.toml")),
        "{row}: cargo is not named the census descriptor"
    );
    let ws = nros_tests::project_root()
        .join("packages/testing/nros-tests/fixtures")
        .join(row);
    assert!(
        ws.join("build/nros/census/owned/talker_bringup/zephyr.census.json")
            .is_file(),
        "{row}: the census is not at the workspace root"
    );
    assert!(
        !ws.join("src/build").exists(),
        "{row}: build output landed under src/ ({bringup_rel} placed at the wrong root)"
    );
    assert_held(
        build_dir,
        &ws.join("build/talker_bringup__zephyr/resolved-message-bounds.cmake"),
        "message_bound_knobs.cmake",
        "message-bound sizes of an owned entry (issue 2862)",
    );
    Ok(())
}

/// The bringup at `src/talker_bringup`. On main the configure stopped on its
/// sizing-descriptor promise: the module named a descriptor nothing wrote.
#[test]
fn an_owned_west_entry_is_sized_by_its_census() -> nros_tests::TestResult<()> {
    assert_census_sized("west_owned_entry_census_flat", "src/talker_bringup")
}

/// The bringup nested at `src/test_bringup/talker_bringup`. On main the hook
/// skipped `nros configure` ("not in a `<workspace>/src/` directory") and
/// every pool kept its default.
#[test]
fn a_nested_bringup_s_owned_west_entry_is_sized_by_its_census() -> nros_tests::TestResult<()> {
    assert_census_sized(
        "west_owned_entry_census_nested",
        "src/test_bringup/talker_bringup",
    )
}

/// One `KEY:TYPE=value` entry of a CMake cache, by key.
fn cache_value(cache: &str, key: &str) -> Option<String> {
    cache.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.split_once(':').map_or(k, |(n, _)| n) == key).then(|| v.to_string())
    })
}

/// #6000 -- an owned west entry that builds two programs is a sysbuild
/// build, one image per program, and EVERY nano-ros setting `nros build`
/// passes reaches BOTH images. Sysbuild hands an image its variables only
/// through `zephyr_get`, so without the module's import none did: in the
/// first prototype the images even disagreed on the C or C++ API.
#[test]
fn both_images_of_a_two_program_entry_get_every_setting() -> nros_tests::TestResult<()> {
    let row = "west_owned_entry_two_programs";
    let top = nros_tests::fixtures::require_west_fixture(row, "CMakeCache.txt")?;
    let dir = top.parent().expect("west fixture build dir");
    let top = read(&top);
    let listed = cache_value(&top, "NROS_SYSBUILD_CARRIERS").expect("the run lists its carriers");
    let carriers: Vec<&str> = listed.split(';').collect();
    // #6351 -- each image checks its platform against the board's, so
    // the declared platform must reach every image too.
    for must in [
        "NROS_DECLARED_PLATFORM",
        "NROS_IMAGE",
        "NROS_IMAGE_LANGUAGE",
        "NROS_IMAGE_SYSTEM_DIR",
        "NROS_OWNED_ENTRY",
    ] {
        assert!(
            carriers.contains(&must),
            "`{must}` is not among the carriers: {listed}"
        );
    }
    // The default image is the package dir's; the second is the program's.
    let mut configs = Vec::new();
    for (image, program) in [("two_prog", "prog_small"), ("prog_large", "prog_large")] {
        let cache = read(&dir.join(image).join("CMakeCache.txt"));
        assert_eq!(
            cache_value(&cache, "NROS_ZEPHYR_PROGRAM").as_deref(),
            Some(program),
            "image `{image}` builds the wrong program"
        );
        for var in &carriers {
            assert_eq!(
                cache_value(&cache, var),
                cache_value(&top, var),
                "image `{image}` did not get `{var}` as the build passed it"
            );
        }
        configs.push(read(&dir.join(image).join("zephyr/.config")));
    }
    assert_eq!(
        configs[0], configs[1],
        "the two images of one owned entry configured different Kconfig"
    );
    Ok(())
}

/// #6000 -- the same two-program entry configured AGAIN in its sysbuild build
/// dir (`west_owned_entry_two_programs_reconfigured`). Every value the module
/// writes is a FORCE'd cache entry, and a reused dir keeps both the sysbuild
/// cache and each image's, so a carrier dropped from the list, a carrier
/// passed empty and a programs list that emptied must each leave nothing old
/// behind. A fresh dir cannot show any of these.
#[test]
fn a_reconfigured_two_program_entry_keeps_no_stale_setting() -> nros_tests::TestResult<()> {
    let row = "west_owned_entry_two_programs_reconfigured";
    let stamp = nros_tests::fixtures::require_compile_check(row)?;
    let dir = stamp.parent().expect("the row dir");
    let images = [("two_prog", "prog_small"), ("prog_large", "prog_large")];

    // a: two probe carriers added; both images hold them.
    for (image, program) in images {
        let cache = read(&dir.join("a").join(format!("{image}.CMakeCache.txt")));
        assert_eq!(
            cache_value(&cache, "NROS_ZEPHYR_PROGRAM").as_deref(),
            Some(program)
        );
        assert_eq!(
            cache_value(&cache, "NROS_TEST_DROPPED").as_deref(),
            Some("old"),
            "{image}"
        );
        assert_eq!(
            cache_value(&cache, "NROS_TEST_EMPTIED").as_deref(),
            Some("filled"),
            "{image}"
        );
    }
    // b: one dropped from the list, one passed empty.
    for (image, program) in images {
        let cache = read(&dir.join("b").join(format!("{image}.CMakeCache.txt")));
        assert_eq!(
            cache_value(&cache, "NROS_ZEPHYR_PROGRAM").as_deref(),
            Some(program)
        );
        assert_eq!(
            cache_value(&cache, "NROS_TEST_DROPPED"),
            None,
            "image `{image}` kept a carrier the reconfigure dropped from the list"
        );
        assert_eq!(
            cache_value(&cache, "NROS_TEST_EMPTIED").as_deref(),
            Some(""),
            "image `{image}` kept the old value of a carrier the reconfigure passed empty"
        );
    }
    // c: no programs. No program may survive, in sysbuild's cache or the
    // default image's, or the default image would build one and skip the rest.
    let sysbuild = read(&dir.join("c/sysbuild.CMakeCache.txt"));
    let stale: Vec<&str> = sysbuild
        .lines()
        .filter(|l| {
            l.split(':')
                .next()
                .is_some_and(|k| k.ends_with("_NROS_ZEPHYR_PROGRAM"))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "the sysbuild cache kept a program: {stale:?}"
    );
    let default = read(&dir.join("c/two_prog.CMakeCache.txt"));
    assert_eq!(
        cache_value(&default, "NROS_ZEPHYR_PROGRAM"),
        None,
        "the default image kept its program after a configure that names none"
    );
    Ok(())
}
