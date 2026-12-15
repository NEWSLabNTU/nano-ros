// phase-439 W4 — the `nros-rmw.toml` descriptor, read at RUNTIME as well as at
// build time (RFC-0094 D5, issues 1214/1215/1216).
//
// **This module is `include!`d by `build.rs`** as well as compiled into the
// library, exactly like its sibling `serdes_descriptor.rs`, and for the same
// reason: `build.rs` may not use `toml`, which is an ordinary dependency rather
// than a build-dependency, and adding a build-dependency would move
// `Cargo.lock`.
//
// One parser, two callers, on purpose. Until this wave there were two answers
// to "what does `nros-rmw.toml` say": `build.rs`'s private `parse()` (in-tree
// backends only, baked into the binary at compile time) and nothing at all for
// an out-of-tree one — which is issue 1214's whole shape, a provider the scan
// FINDS and the dispatch calls unknown. `resolve_rmw_in` reads a descriptor
// through this module at selection time; `build.rs` reads the in-tree ones
// through it at compile time; there is no second spelling to drift.
//
// Everything here is std-only and dependency-free for that reason. A path is
// never opened here — callers hand in TEXT — so the same functions serve a
// build script walking `packages/rmw/` and a resolver holding a `ScanResult`.

/// The provider kind these descriptors belong to.
pub const RMW_KIND: &str = "rmw";

/// How a backend reaches the final link (RFC-0094 D5).
///
/// This is the fact the root `CMakeLists.txt` used to encode as an `if/elseif`
/// chain on backend NAMES — `zenoh OR xrce` in one arm, `cyclonedds` in the
/// next, and a `FATAL_ERROR` naming a closed set for everything else, which is
/// how `uorb` came to be advertised in the cache drop-down and rejected at
/// configure (issue 1215). A backend declares its strategy; nothing central
/// enumerates backends.
pub const LINK_STRATEGIES: &[&str] = &[LINK_UMBRELLA, LINK_CMAKE];

/// The backend is a Rust rlib BUNDLED into the C/C++ umbrella staticlib
/// (`libnros_c.a` / `libnros_cpp.a`) and anchored there by a `#[used]` static.
/// The root adds nothing to the link line — there is no separate archive.
pub const LINK_UMBRELLA: &str = "umbrella";

/// The backend is a CMake project. The root `add_subdirectory()`s the
/// directory the descriptor names and whole-archives the target it names into
/// both umbrellas, because the backend's registration object is referenced by
/// nothing and a plain archive link would drop it.
pub const LINK_CMAKE: &str = "cmake";

/// `[rmw.config].format` values (RFC-0109 D8). A FILE-FORMAT axis, which the
/// toolchain implements once per format and a backend picks by name:
///
/// - `verbatim-xml` — the file's bytes reach the backend unchanged, which
///   parses them on the target (CycloneDDS's `dds_create_domain`). The host
///   checks only that its `<Domain id>` agrees with the image's domain.
/// - `session-json5` — a json5 session config the target cannot parse, lowered
///   on the host to the backend's session properties and baked
///   (`nros-zenoh-session-config`).
pub const CONFIG_FORMATS: &[&str] = &["verbatim-xml", "session-json5"];

/// The board capability vocabulary `[rmw.needs]` is written in: the keys of a
/// board definition's `[board.capabilities]` (RFC-0135 D8).
pub const BOARD_CAPABILITIES: &[&str] = &["heap", "atomics", "threads"];

/// `[rmw.host].peer` values (issue 2381): what the backend needs running on
/// the HOST side of an image's link, which is what `nros run --router auto`
/// starts. A closed vocabulary because nros must know how to START each one;
/// a backend never names itself here, it names the peer it needs, so an
/// out-of-tree zenoh-based backend states `zenoh-router` and gets one.
///
/// - `zenoh-router` -- `rmw_zenohd`, listening on the image's locator;
/// - `xrce-agent` -- a micro-XRCE-DDS agent on the locator or serial port;
/// - `none` -- nothing: the backend finds its peers itself (DDS discovery),
///   or never leaves the target (uORB).
pub const HOST_PEERS: &[&str] = &["zenoh-router", "xrce-agent", "none"];

/// `[rmw.zephyr].module_backend` (issue 2372) names a member of the nano-ros
/// Zephyr module's `choice NROS_RMW_BACKEND`: a Zephyr image always selects
/// one member, and that member decides what the module compiles (zenoh-pico,
/// the XRCE client, the Cyclone C++ library) and which Kconfig knobs exist. A
/// backend names the member it needs, never itself, so an out-of-tree backend
/// that delegates to zenoh states `zenoh` and gets zenoh-pico's Zephyr port.
///
/// The set is no longer a literal here (phase-581 W8, RFC-0140 D6 amending
/// RFC-0071 D18): it is the in-tree members (an in-tree descriptor whose
/// `module_backend` names itself) plus
/// every scanned backend that is its own Zephyr module (`[rmw.zephyr] module`,
/// `RmwIndex::zephyr_module_backends`). The parser checks only the word's
/// shape; which words exist is a question about a scan.
///
/// The Kconfig symbol of a member, `NROS_RMW_<TOKEN>`, from the canonical name
/// the way `derived_descriptor::c_define_token` derives it.
#[must_use]
pub fn zephyr_member_symbol(canonical: &str) -> String {
    format!(
        "NROS_RMW_{}",
        crate::derived_descriptor::c_define_token(canonical)
    )
}

/// What a backend's `nros-rmw.toml` says.
///
/// Split into what convention CANNOT produce (the fields below) and what it
/// can (the `stated_*` fields, which exist only so a descriptor written
/// against the older shape can be checked for agreement rather than silently
/// preferred — RFC-0087 D4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RmwDescriptor {
    /// `[rmw].cpp_define` — the define `nros-cpp` puts on its INTERFACE.
    /// NOT derivable: spellings are inconsistent across backends by history
    /// (`_CFFI` on two, bare on two) and consumer headers `#if` on them.
    pub cpp_define: String,
    /// The cmake target the backend's own `CMakeLists.txt` creates —
    /// `[rmw.provides.cmake].target`, or the legacy top-level
    /// `[rmw].cmake_target`.
    pub cmake_target: String,
    /// `[rmw.provides.cmake].dir` — the backend's cmake project, relative to
    /// the descriptor. `"."` in every in-tree backend; kept because a provider
    /// may legitimately put its `CMakeLists.txt` in a subdirectory.
    pub cmake_dir: String,
    /// Whether a `[rmw.provides.cmake]` table was present at all.
    pub has_cmake_provision: bool,
    /// `[rmw.provides.cargo] crate` — the backend's own cargo crate, which an
    /// image whose board does not link it depends on directly (RFC-0071 D15).
    /// Empty: the descriptor names none.
    pub cargo_crate: String,
    /// Whether a `[rmw.provides.cargo]` table was present at all.
    pub has_cargo_provision: bool,
    /// `[rmw.link].rlib_dep` — the Rust backend crate bundled into the
    /// umbrella, or empty for a backend that is not Rust.
    pub rlib_dep: String,
    /// `[rmw.link].needs_cxx_linker` — force the C++ linker driver.
    pub needs_cxx_linker: bool,
    /// `[rmw.link].strategy`, or the derivation in [`derive_link_strategy`].
    pub link_strategy: String,
    /// `[rmw.link].edition_feature` — this backend's own feature for a ROS
    /// edition, with `{edition}` where the edition goes (`ros-{edition}`), or
    /// empty for a backend whose wire does not depend on it. The C/C++ road
    /// appends `<rlib_dep>/<feature>` so the umbrella crates never name the
    /// backend (RFC-0071). Issue 1893: without it a jazzy zenoh image keyed
    /// Humble's `TypeHashNotSupported`.
    pub edition_feature: String,
    /// `[rmw.capabilities]` — capability name -> THIS backend's own feature.
    /// An open vocabulary by design (RFC-0071 D6): core never learns the
    /// right-hand side, so a third-party backend can offer a capability
    /// nano-ros has never heard of.
    pub capabilities: Vec<(String, String)>,
    /// `[rmw.facts]` — what the backend's wire does, stated as booleans
    /// (issue 2174). Unlike a capability, a fact lowers to no feature: it is
    /// read by checks that need to know what the backend can carry, such as
    /// `request_source_timestamp` (does a service request arrive with the
    /// client's send time?). An open vocabulary for the same reason as
    /// capabilities: core never names a backend (RFC-0071), so the backend
    /// states the fact and a check asks for it by key. A fact the descriptor
    /// does not state is UNKNOWN, never false.
    pub facts: Vec<(String, bool)>,
    /// `[rmw.realtime.startup]`, filled by the resolver from the realtime
    /// profile: the backend's session set-up and discovery bounds, µs, each
    /// `None` when it states none.
    pub startup_us: (Option<u64>, Option<u64>),
    /// `[rmw.needs]` — what the backend needs from a board, in the board's
    /// own capability vocabulary ([`BOARD_CAPABILITIES`]; RFC-0135 D8). Each
    /// entry is a capability stated `true`; a capability stated `false` or
    /// left out is not needed. The pre-build compatibility check compares
    /// these with the board's `[board.capabilities]`. A closed vocabulary,
    /// unlike `[rmw.facts]`: a need no board can state is a need no board can
    /// meet, so a misspelling is refused rather than carried.
    pub needs: Vec<String>,
    /// The Rust crate whose registration function an image calls to put this
    /// backend in the cffi registry (RFC-0071 D11):
    /// `[rmw.provides.cargo] register_crate`, else the backend's own
    /// `[rmw.provides.cargo] crate` once a `register` function is stated.
    /// Empty: the backend registers through the C ABI only.
    pub register_crate: String,
    /// `[rmw.provides.cargo] register` — that function's name inside
    /// `register_crate`, called as `<crate>::<register>()`. Defaults to
    /// `register` when a crate is named.
    pub register_fn: String,
    /// `[rmw.provides.cargo] type_register_crate` — for a backend with the
    /// `needs-type-descriptors` capability, the crate whose
    /// `register::<T>()` stages one message type (RFC-0071 D11).
    pub type_register_crate: String,
    /// `[rmw.provides.cargo] register_dir` — the directory of `register_crate`,
    /// relative to this descriptor (default `.`). A generated C/C++ umbrella
    /// path-depends on it (RFC-0071 D9); XRCE's register crate is a sibling.
    pub register_dir: String,
    /// `[rmw.provides.cargo.platform_features]` — the backend crate's feature
    /// for each nros platform feature an image may select (`platform-posix =
    /// "platform-posix"`, `platform-mps2-an385 = "platform-bare-metal"`). The
    /// umbrella forwards the image's platform through it; `nros-c` used to do
    /// so with `nros-rmw-zenoh?/platform-*` lines (RFC-0071 D9).
    pub platform_features: Vec<(String, String)>,
    /// `[rmw.codegen].per_message` — a cmake command run per message type.
    pub per_message_hook: String,
    /// `[rmw.config].file` — the backend's own configuration file, relative
    /// to a `system.toml` (RFC-0109 D8, phase-514 W3): the document the
    /// middleware reads, found by convention because the backend is declared.
    /// Empty: the backend has no file format (XRCE, uORB).
    pub config_file: String,
    /// `[rmw.config].format` — how the toolchain carries that file
    /// ([`CONFIG_FORMATS`]): handed over verbatim, or lowered on the host.
    pub config_format: String,
    /// `[rmw.config].retired` — an older file a bringup may still ship, which
    /// sync refuses naming `config_file`. Empty: none.
    pub config_retired: String,
    /// `[rmw.host].peer` -- one of [`HOST_PEERS`], or empty when the
    /// descriptor does not say. Empty is UNKNOWN, never `none`: an in-tree
    /// descriptor must state it (`build.rs`, `check-rmw-descriptors`), and
    /// `nros run --router auto` refuses an image whose backend leaves it out
    /// rather than start nothing silently (issue 2381).
    pub host_peer: String,
    /// `[rmw.zephyr].module_backend` -- a member of the module's RMW choice
    /// (see [`zephyr_member_symbol`]), or empty when the descriptor does not
    /// say. Empty, with no [`Self::zephyr_module`] either, means the backend
    /// has no Zephyr build: a Zephyr image naming it is refused at configure,
    /// naming the line to add, rather than built over a module default (issue
    /// 2372).
    pub zephyr_module_backend: String,
    /// `[rmw.zephyr].module` (phase-581 W8, RFC-0140 D6) -- the directory,
    /// relative to the descriptor, that holds this backend's own Zephyr
    /// `module.yml`. Zephyr finds a module's `module.yml` at
    /// `<module root>/zephyr/`, so the directory is named `zephyr` and its
    /// parent is the module root the hook adds to `ZEPHYR_EXTRA_MODULES`. Such
    /// a backend is a member of the choice itself, `NROS_RMW_<TOKEN>`. Empty:
    /// the backend brings no Zephyr module.
    pub zephyr_module: String,

    // ---- restatements of derivable facts (RFC-0087 D4) --------------------
    /// `[rmw].names`, if the descriptor still restates the announcements.
    pub stated_names: Vec<String>,
    pub stated_cargo_feature: String,
    pub stated_cmake_value: String,
    pub stated_c_define_token: String,
}

/// Parse an `nros-rmw.toml`.
///
/// Line-oriented, matching `serdes_descriptor::parse_serdes_descriptor` and
/// `NanoRosCapabilities.cmake`'s `file(STRINGS … REGEX …)`: the descriptor
/// shape is flat `key = value` under one table, and it is ours.
///
/// `origin` names the file in error messages; it is never opened here.
///
/// Unknown keys are IGNORED rather than rejected, deliberately — the four
/// in-tree descriptors carry `[rmw.provides.cargo]` tables that no consumer
/// reads yet, and a forward-compatible reader is what lets a wave add a field
/// without every older descriptor becoming unparsable. An unknown value for a
/// key that IS read is a different matter and errors below.
pub fn parse_rmw_descriptor(text: &str, origin: &str) -> Result<RmwDescriptor, String> {
    let mut d = RmwDescriptor {
        cmake_dir: ".".to_string(),
        ..RmwDescriptor::default()
    };
    let mut section = String::new();
    let mut cargo_crate = String::new();

    // phase-581 W8 -- the inside of a TOML multi-line string (`help = """`, the
    // Kconfig member definitions `scripts/gen-rmw-choice.py` reads) is text,
    // never a key or a table header, so it is skipped whole.
    let mut in_multiline = false;
    for raw in text.lines() {
        let quotes = raw.matches("\"\"\"").count();
        if in_multiline {
            in_multiline = quotes % 2 == 0;
            continue;
        }
        if quotes % 2 == 1 {
            in_multiline = true;
            continue;
        }
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            if section == "rmw.provides.cmake" {
                d.has_cmake_provision = true;
            }
            if section == "rmw.provides.cargo" {
                d.has_cargo_provision = true;
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let scalar = || value.trim_matches('"').to_string();
        let list = || {
            value
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split(',')
                .map(|x| x.trim().trim_matches('"').to_string())
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
        };
        match (section.as_str(), key) {
            ("rmw", "cpp_define") => d.cpp_define = scalar(),
            ("rmw", "cmake_target") => d.cmake_target = scalar(),
            ("rmw", "names") => d.stated_names = list(),
            ("rmw", "cargo_feature") => d.stated_cargo_feature = scalar(),
            ("rmw", "cmake_value") => d.stated_cmake_value = scalar(),
            ("rmw", "c_define_token") => d.stated_c_define_token = scalar(),
            // phase-506 W4d — the `nros-c`/`nros-cpp` feature this restated is
            // gone (RFC-0071 D9), so stating it is refused, not ignored.
            ("rmw", "cffi_feature") => {
                return Err(format!(
                    "{origin}: [rmw].cffi_feature is retired — `nros-c` and `nros-cpp` \
                     have no backend features any more. Delete the line."
                ));
            }
            ("rmw.provides.cmake", "target") => d.cmake_target = scalar(),
            ("rmw.provides.cmake", "dir") => d.cmake_dir = scalar(),
            ("rmw.provides.cargo", "crate") => cargo_crate = scalar(),
            ("rmw.provides.cargo", "register_crate") => d.register_crate = scalar(),
            ("rmw.provides.cargo", "register") => d.register_fn = scalar(),
            ("rmw.provides.cargo", "type_register_crate") => d.type_register_crate = scalar(),
            ("rmw.provides.cargo", "register_dir") => d.register_dir = scalar(),
            ("rmw.provides.cargo.platform_features", k) => {
                d.platform_features.push((k.to_string(), scalar()))
            }
            ("rmw.link", "rlib_dep") => d.rlib_dep = scalar(),
            ("rmw.link", "needs_cxx_linker") => d.needs_cxx_linker = value == "true",
            ("rmw.link", "strategy") => d.link_strategy = scalar(),
            // RFC-0071 D9 (phase-506 W4d): the `nros-c` feature this named is
            // gone — the image crate bundles a backend by DEPENDING on it — so a
            // descriptor still stating one is refused rather than ignored.
            ("rmw.link", "c_cffi_feature") => {
                return Err(format!(
                    "{origin}: [rmw.link].c_cffi_feature is retired — `nros-c` and \
                     `nros-cpp` name no backend; an image bundles the \
                     backend through `[rmw.provides.cargo] crate`. Delete the line."
                ));
            }
            ("rmw.link", "edition_feature") => d.edition_feature = scalar(),
            ("rmw.capabilities", k) => d.capabilities.push((k.to_string(), scalar())),
            // GitHub #6765 -- a backend that runs no task of its own, or holds
            // no lock a callback takes, says so with an empty list. That is a
            // stated fact, read by the resolver's TOML reader like any
            // `[[rmw.facts.tasks]]` / `[[rmw.facts.locks]]` rows; leaving the
            // key out still means nobody stated it. Rows are written as
            // tables, so an inline list here is only ever the empty one.
            ("rmw.facts", k @ ("tasks" | "locks")) => {
                if value.replace(char::is_whitespace, "") != "[]" {
                    return Err(format!(
                        "{origin}: [rmw.facts].{k} = {value} — `{k} = []` states that the \
                         backend has none; state each one as a `[[rmw.facts.{k}]]` row"
                    ));
                }
            }
            ("rmw.facts", k) => {
                let v = match value {
                    "true" => true,
                    "false" => false,
                    other => {
                        return Err(format!(
                            "{origin}: [rmw.facts].{k} = {other} — a fact is `true` or \
                             `false`; leave it out when it is not known"
                        ));
                    }
                };
                d.facts.push((k.to_string(), v));
            }
            ("rmw.needs", k) => {
                if !BOARD_CAPABILITIES.contains(&k) {
                    return Err(format!(
                        "{origin}: [rmw.needs].{k} — a need is one of the board \
                         capabilities {BOARD_CAPABILITIES:?}, the vocabulary \
                         `[board.capabilities]` states"
                    ));
                }
                match value {
                    "true" => d.needs.push(k.to_string()),
                    "false" => {}
                    other => {
                        return Err(format!(
                            "{origin}: [rmw.needs].{k} = {other} — a need is `true` or \
                             `false`"
                        ));
                    }
                }
            }
            ("rmw.codegen", "per_message") => d.per_message_hook = scalar(),
            ("rmw.config", "file") => d.config_file = scalar(),
            ("rmw.config", "format") => d.config_format = scalar(),
            ("rmw.config", "retired") => d.config_retired = scalar(),
            ("rmw.host", "peer") => d.host_peer = scalar(),
            ("rmw.zephyr", "module_backend") => d.zephyr_module_backend = scalar(),
            ("rmw.zephyr", "module") => d.zephyr_module = scalar(),
            _ => {}
        }
    }

    if !d.config_file.is_empty() && !CONFIG_FORMATS.contains(&d.config_format.as_str()) {
        return Err(format!(
            "{origin}: [rmw.config].format = {:?} — one of {CONFIG_FORMATS:?} \
             (`[rmw.config].file` is set, so the toolchain must know how to carry it)",
            d.config_format
        ));
    }
    if !d.host_peer.is_empty() && !HOST_PEERS.contains(&d.host_peer.as_str()) {
        return Err(format!(
            "{origin}: [rmw.host].peer = {:?} -- one of {} (what this backend \
             needs running on the host side of the link)",
            d.host_peer,
            HOST_PEERS.join(" | ")
        ));
    }
    if !d.zephyr_module_backend.is_empty()
        && !d
            .zephyr_module_backend
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "{origin}: [rmw.zephyr].module_backend = {:?} -- the canonical name of \
             a member of the nano-ros Zephyr module's RMW choice (an in-tree \
             backend, or one that is its own Zephyr module)",
            d.zephyr_module_backend
        ));
    }
    if !d.zephyr_module.is_empty() {
        if !d.zephyr_module_backend.is_empty() {
            // A Zephyr image selects ONE member of the choice: its own, or the
            // one it is built over. Both cannot be selected.
            return Err(format!(
                "{origin}: [rmw.zephyr] states both `module` and `module_backend` -- \
                 a backend that is its own Zephyr module is its own member of the \
                 RMW choice; one built over another member names that member. \
                 Keep one"
            ));
        }
        let rel = std::path::Path::new(&d.zephyr_module);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || rel.file_name().and_then(|f| f.to_str()) != Some("zephyr")
        {
            return Err(format!(
                "{origin}: [rmw.zephyr].module = {:?} -- the directory in this \
                 package that holds its Zephyr `module.yml`, relative and inside \
                 the package, and named `zephyr` (Zephyr looks for \
                 `<module root>/zephyr/module.yml`)",
                d.zephyr_module
            ));
        }
    }
    if !d.link_strategy.is_empty() && !LINK_STRATEGIES.contains(&d.link_strategy.as_str()) {
        return Err(format!(
            "{origin}: [rmw.link].strategy is {:?}, which is not one of {} — a typo \
             here would produce a build that links no backend and says nothing",
            d.link_strategy,
            LINK_STRATEGIES.join(" | ")
        ));
    }
    if !d.edition_feature.is_empty() {
        if !d.edition_feature.contains("{edition}") {
            return Err(format!(
                "{origin}: [rmw.link].edition_feature is {:?}, which has no `{{edition}}` — \
                 every edition would select the same feature",
                d.edition_feature
            ));
        }
        if d.rlib_dep.is_empty() {
            return Err(format!(
                "{origin}: [rmw.link].edition_feature needs an `rlib_dep` — it is a feature \
                 OF that crate, and a backend that is not bundled has nowhere to receive it"
            ));
        }
    }
    if d.register_dir.is_empty() {
        d.register_dir = ".".to_string();
    }
    if !d.register_crate.is_empty() && d.register_fn.is_empty() {
        d.register_fn = "register".to_string();
    }
    if !d.register_fn.is_empty() && d.register_crate.is_empty() {
        d.register_crate = cargo_crate.clone();
    }
    d.cargo_crate = cargo_crate;
    if !d.register_fn.is_empty() && d.register_crate.is_empty() {
        return Err(format!(
            "{origin}: [rmw.provides.cargo].register names a function but no `crate` \
             holds it — the registration call would have no path"
        ));
    }
    if d.link_strategy.is_empty() {
        d.link_strategy = derive_link_strategy(&d.rlib_dep, &d.cmake_target)
            .ok_or_else(|| {
                format!(
                    "{origin}: cannot tell how this backend reaches the link. Declare \
                     `[rmw.link] rlib_dep = \"<crate>\"` (bundled into the C/C++ \
                     umbrella), or `[rmw.provides.cmake] target = \"<cmake target>\"` \
                     (a CMake project the build add_subdirectory()s), or state \
                     `[rmw.link] strategy` outright."
                )
            })?
            .to_string();
    }

    Ok(d)
}

/// The link strategy a descriptor gets when it states none.
///
/// A Rust backend names the rlib the umbrella bundles, which IS the statement
/// that nothing separate reaches the link line. Anything else that names a
/// cmake target is a CMake project the build must add and whole-archive.
/// Neither: there is no answer, and guessing one produces an image with no
/// backend registered and no diagnostic (issue 0155's failure mode).
#[must_use]
pub fn derive_link_strategy(rlib_dep: &str, cmake_target: &str) -> Option<&'static str> {
    if !rlib_dep.is_empty() {
        Some(LINK_UMBRELLA)
    } else if !cmake_target.is_empty() {
        Some(LINK_CMAKE)
    } else {
        None
    }
}

impl RmwDescriptor {
    /// Does a generated image crate (`cmake/NanoRosImageCrate.cmake`,
    /// `nros_image_backend()`) bundle this backend into the image's own
    /// staticlib? True for a [`LINK_UMBRELLA`] backend with a Rust register
    /// crate: the image crate depends on it and anchors its registration.
    /// Anything else is left for the build around the crate to link (a CMake
    /// road whole-archives a [`LINK_CMAKE`] target), so a road that links the
    /// image staticlib ALONE, such as the NuttX make road, cannot build it.
    ///
    /// The one decision: `nros dev rmw dispatch` emits it as
    /// `NROS_RMW_IMAGE_BUNDLED`, which `nros_image_backend()` reads.
    #[must_use]
    pub fn image_crate_bundles(&self) -> bool {
        self.link_strategy == LINK_UMBRELLA && !self.register_crate.is_empty()
    }
}

/// A descriptor may restate a derivable field; it may not disagree with it.
///
/// Empty means "not stated" — after phase-420 W5 the field's whole point is to
/// be absent. `check-derived-descriptor-fields` is the buildless form of this
/// same rule; this is the copy that fires for anyone who builds or resolves.
pub fn agree_with_convention(
    origin: &str,
    field: &str,
    stated: &str,
    derived: &str,
) -> Result<(), String> {
    if !stated.is_empty() && stated != derived {
        // RFC-0087 D4.
        return Err(format!(
            "{origin}: [rmw].{field} states {stated:?} but convention derives \
             {derived:?}. Delete the field — it is derived from the \
             provider's announced name — or fix the name it disagrees with."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rust_backend_defaults_to_the_umbrella_strategy() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"NROS_RMW_ACME\"\n[rmw.link]\nrlib_dep = \"nros-rmw-acme\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.link_strategy, LINK_UMBRELLA);
        assert_eq!(d.rlib_dep, "nros-rmw-acme");
        assert!(!d.has_cmake_provision);
    }

    #[test]
    fn a_cmake_backend_defaults_to_the_cmake_strategy() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"NROS_RMW_ACME\"\n\
             [rmw.provides.cmake]\ndir = \".\"\ntarget = \"nros_rmw_acme\"\n\
             [rmw.link]\nrlib_dep = \"\"\nneeds_cxx_linker = true\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.link_strategy, LINK_CMAKE);
        assert_eq!(d.cmake_target, "nros_rmw_acme");
        assert_eq!(d.cmake_dir, ".");
        assert!(d.has_cmake_provision);
        assert!(d.needs_cxx_linker);
    }

    #[test]
    fn a_backend_that_names_no_route_to_the_link_is_refused() {
        let err = parse_rmw_descriptor("[rmw]\ncpp_define = \"X\"\n", "acme").unwrap_err();
        assert!(
            err.contains("cannot tell how this backend reaches the link"),
            "{err}"
        );
    }

    // Issue 2381 -- the host peer is a declared fact, one of a closed set.
    #[test]
    fn the_host_peer_is_read_from_rmw_host() {
        for peer in HOST_PEERS {
            let d = parse_rmw_descriptor(
                &format!(
                    "[rmw]\ncpp_define = \"X\"\n[rmw.host]\npeer = \"{peer}\"\n\
                     [rmw.link]\nrlib_dep = \"a\"\n"
                ),
                "acme",
            )
            .unwrap();
            assert_eq!(d.host_peer, *peer);
        }
    }

    // Issue 2381 -- left out is UNKNOWN (empty), never defaulted to `none`;
    // the consumers decide (build.rs refuses in-tree, `nros run` refuses an
    // auto router).
    #[test]
    fn an_unstated_host_peer_is_unknown_not_none() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.host_peer, "");
    }

    #[test]
    fn a_typoed_host_peer_is_refused() {
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.host]\npeer = \"zenohd\"\n\
             [rmw.link]\nrlib_dep = \"a\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(
            err.contains("zenohd") && err.contains("zenoh-router"),
            "{err}"
        );
    }

    // Issue 2372 -- the Zephyr module backend is a declared fact; left out,
    // the backend has no Zephyr build. phase-581 W8 -- which words exist is a
    // scan's question (`RmwIndex::zephyr_module_backends`), so the parser
    // checks the word's shape only.
    #[test]
    fn the_zephyr_module_backend_is_read_and_checked() {
        for b in ["zenoh", "xrce", "cyclonedds", "acme"] {
            let d = parse_rmw_descriptor(
                &format!(
                    "[rmw]\ncpp_define = \"X\"\n[rmw.zephyr]\nmodule_backend = \"{b}\"\n\
                     [rmw.link]\nrlib_dep = \"a\"\n"
                ),
                "acme",
            )
            .unwrap();
            assert_eq!(d.zephyr_module_backend, b);
        }
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.zephyr_module_backend, "");
        assert_eq!(d.zephyr_module, "");
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.zephyr]\nmodule_backend = \"Zenoh Pico\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(err.contains("\"Zenoh Pico\""), "{err}");
    }

    // phase-581 W8 (RFC-0140 D6) -- a backend that is its own Zephyr module
    // names the directory holding its `module.yml`; it cannot also be built
    // over another member, and the directory is a relative `zephyr`.
    #[test]
    fn a_backend_names_its_own_zephyr_module() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.zephyr]\nmodule = \"zephyr\"\n",
            "stub",
        )
        .unwrap();
        assert_eq!(d.zephyr_module, "zephyr");
        assert_eq!(d.zephyr_module_backend, "");
        let both = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.zephyr]\nmodule = \"zephyr\"\n\
             module_backend = \"zenoh\"\n",
            "stub",
        )
        .unwrap_err();
        assert!(
            both.contains("both `module` and `module_backend`"),
            "{both}"
        );
        for bad in ["/abs/zephyr", "../zephyr", "zephyr-module"] {
            let e = parse_rmw_descriptor(
                &format!("[rmw]\ncpp_define = \"X\"\n[rmw.zephyr]\nmodule = \"{bad}\"\n"),
                "stub",
            )
            .unwrap_err();
            assert!(e.contains("named `zephyr`"), "{bad}: {e}");
        }
        assert_eq!(zephyr_member_symbol("cyclonedds"), "NROS_RMW_CYCLONEDDS");
    }

    // phase-581 W8 -- the inside of a multi-line string is text: a help line
    // that looks like a table header or a key changes nothing.
    #[test]
    fn a_multiline_string_is_skipped() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.zephyr]\nmodule_backend = \"zenoh\"\n\
             [rmw.zephyr.kconfig]\nhelp = \"\"\"\n[rmw.host]\npeer = \"bogus\"\n\"\"\"\n\
             [rmw.host]\npeer = \"none\"\n",
            "x",
        )
        .unwrap();
        assert_eq!(d.host_peer, "none");
        assert_eq!(d.zephyr_module_backend, "zenoh");
    }

    #[test]
    fn a_typoed_strategy_is_refused_rather_than_defaulted() {
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\nstrategy = \"umbrela\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(err.contains("umbrela"), "{err}");
    }

    // Issue 1893 — the edition feature is a template OF the bundled rlib.
    #[test]
    fn an_edition_feature_is_a_template_of_the_bundled_rlib() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             edition_feature = \"ros-{edition}\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.edition_feature, "ros-{edition}");

        let no_slot = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             edition_feature = \"ros-jazzy\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(no_slot.contains("{edition}"), "{no_slot}");

        let no_rlib = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.provides.cmake]\ntarget = \"t\"\n\
             [rmw.link]\nedition_feature = \"ros-{edition}\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(no_rlib.contains("rlib_dep"), "{no_rlib}");
    }

    #[test]
    fn capabilities_are_an_open_vocabulary() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.capabilities]\nnever-heard-of-it = \"acme-feature\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(
            d.capabilities,
            vec![("never-heard-of-it".to_string(), "acme-feature".to_string())]
        );
    }

    /// RFC-0135 D8 -- `[rmw.needs]` is the board capability vocabulary:
    /// `true` needs it, `false` does not, and any other key or value is
    /// refused rather than carried.
    #[test]
    fn needs_are_board_capabilities_stated_true() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.needs]\nthreads = true\nheap = true\natomics = false\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.needs, vec!["threads".to_string(), "heap".to_string()]);
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.needs]\nthread = true\n",
            "acme",
        )
        .unwrap_err();
        assert!(err.contains("[rmw.needs].thread"), "{err}");
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.needs]\nheap = 1\n",
            "acme",
        )
        .unwrap_err();
        assert!(err.contains("[rmw.needs].heap = 1"), "{err}");
    }

    /// Issue 2174 -- `[rmw.facts]` holds booleans, an open vocabulary, and
    /// a value that is not a boolean is refused rather than read as false.
    #[test]
    fn facts_are_booleans_in_an_open_vocabulary() {
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.facts]\nrequest_source_timestamp = false\nnever-heard-of-it = true\n",
            "acme",
        )
        .unwrap();
        assert_eq!(
            d.facts,
            vec![
                ("request_source_timestamp".to_string(), false),
                ("never-heard-of-it".to_string(), true),
            ]
        );
        let err = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.link]\nrlib_dep = \"a\"\n\
             [rmw.facts]\nrequest_source_timestamp = \"no\"\n",
            "acme",
        )
        .unwrap_err();
        assert!(
            err.contains("[rmw.facts].request_source_timestamp"),
            "{err}"
        );
    }

    #[test]
    fn an_unread_table_does_not_make_a_descriptor_unparsable() {
        // `[rmw.provides.cargo]` is read by nothing today. A reader that
        // rejected it would make every in-tree descriptor unparsable.
        let d = parse_rmw_descriptor(
            "[rmw]\ncpp_define = \"X\"\n[rmw.provides.cargo]\ncrate = \"nros-rmw-acme\"\n\
             [rmw.link]\nrlib_dep = \"nros-rmw-acme\"\n",
            "acme",
        )
        .unwrap();
        assert_eq!(d.link_strategy, LINK_UMBRELLA);
    }

    #[test]
    fn a_restatement_that_disagrees_is_refused() {
        assert!(agree_with_convention("acme", "cmake_value", "acme", "acme").is_ok());
        assert!(agree_with_convention("acme", "cmake_value", "", "acme").is_ok());
        let err = agree_with_convention("acme", "cmake_value", "acme-rmw", "acme").unwrap_err();
        assert!(err.contains("convention derives"), "{err}");
    }

    /// phase-349 W2b — the zenoh descriptor carries zenoh-pico's
    /// `[port.<platform>]` rows, owned by `nros-platform-config`. This line
    /// parser must read them as nothing: the real descriptor parses exactly as
    /// it does with every `[port.*]` / `[[port.*]]` table cut out, and none of
    /// their keys reaches `[rmw.capabilities]`, which records every key it sees.
    #[test]
    fn port_rows_do_not_change_the_zenoh_descriptor_parse() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(
            text.contains("[port."),
            "the zenoh descriptor has no port rows"
        );
        let mut kept = Vec::new();
        let mut in_port = false;
        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with('[') {
                in_port = t.starts_with("[port.") || t.starts_with("[[port.");
            }
            if !in_port {
                kept.push(line);
            }
        }
        let with = parse_rmw_descriptor(&text, "zenoh").unwrap();
        let without = parse_rmw_descriptor(&kept.join("\n"), "zenoh").unwrap();
        assert_eq!(with, without);
    }
}
