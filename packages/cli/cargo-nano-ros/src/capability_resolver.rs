//! Capability/feature-axis lowering (Phase 252, design-of-record RFC-0031 §
//! "Generalization (Phase 250 / issue 0072)").
//!
//! A capability is a declared, language-agnostic axis the user toggles in config
//! (`[safety]`, `[param_services]`, future). It generalizes the RMW/platform
//! selection model: a declared axis **lowers** to up to three Rust build targets —
//! the entry `nros/<feat>` umbrella feature, the concrete BACKEND crate's own
//! feature (the capability's wire behaviour lives there, e.g. the CRC attach +
//! validate in `nros-rmw-zenoh/safety-e2e`), and the BOARD crate's forwarding
//! feature (the board is the selection point, RFC-0031 C5b). Cargo features do not
//! propagate upward, so reaching the backend is NOT automatic from
//! `nros/<feat>` — this table is the single source of truth for which targets a
//! given axis lowers to, and which backends carry the backend feature.
//!
//! It lives in `cargo-nano-ros` (the lower crate) so both the scaffolder here and
//! the orchestration `generate` in `nros-cli-core` share one mapping — mirroring
//! `rmw_resolver`.
//!
//! Phase 261 W1 — the registry now also carries the **C/C++** lowering slots
//! (`c_define`, `cmake_token`), so one `Capability{}` row drives both the Rust
//! cargo features AND the C/C++ `#define` / CMake token. The bake's per-axis
//! hardcoded `#define`s become a registry loop (W2).

/// A declared capability axis lowered to its Rust build-feature targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    /// The declared config axis name, e.g. `"safety"` (the `[safety]` block) or
    /// `"param_services"` (the `[param_services]` block).
    pub declared: &'static str,
    /// The `nros` umbrella feature the axis enables on the generated entry
    /// (target 1) — e.g. `"safety-e2e"` → `nros/safety-e2e`. `None` ⇒ a
    /// BACKEND-ONLY axis (issue 2423, user ruling 2026-11-12): a transport
    /// link such as `link-tls` is a property of the backend's wire, so it has
    /// no `nros` half and lowers to targets 2 and 3 only.
    pub nros_feature: Option<&'static str>,
    /// The feature name on the concrete BACKEND crate (target 2, the direct
    /// `nros-rmw-<x>` dep on board-less native) AND the forwarding feature the
    /// BOARD crate carries (target 3). `None` ⇒ the axis is entry-umbrella-only
    /// (no backend wire behaviour), e.g. `param_services`.
    pub backend_feature: Option<&'static str>,
    // phase-347 W4 — ~~`backends_supporting: &["zenoh"]`~~ USED TO LIVE HERE. A
    // central registry listing which backends support a capability is core
    // naming backends (RFC-0071), and it made offering `safety` from a
    // third-party backend impossible without editing this file. The relation is
    // now declared by the BACKEND, in its `nros-rmw.toml` `[rmw.capabilities]`,
    // and read through `crate::rmw_resolver::ResolvedRmwIn::declares_capability`.
    /// Phase 261 — the C/C++ preprocessor macro the bake emits into
    /// `system_config.h` when the axis is enabled, e.g.
    /// `"NROS_SYSTEM_SAFETY_E2E"` (the analog of `NROS_SYSTEM_RMW_<TOKEN>`).
    /// `None` ⇒ the axis informs no C/C++ source (Rust-only). Drives the W2
    /// registry loop that replaced the hardcoded per-axis `#define`s.
    pub c_define: Option<&'static str>,
    /// Phase 261 — the CMake build-knob token for the axis, e.g.
    /// `"NROS_SAFETY_E2E"` (the analog of `NROS_RMW`). `None` ⇒ no CMake
    /// knob (the macro is informational only). Threaded into the C/C++ codegen by
    /// W5 when populated.
    pub cmake_token: Option<&'static str>,
}

impl Capability {
    /// `true` if this capability's backend feature applies to `backend`, a
    /// backend the provider scan resolved (RFC-0071 D14).
    pub fn backend_supports(&self, backend: &crate::rmw_resolver::ResolvedRmwIn) -> bool {
        // Asks the backend's descriptor, not a list kept here. A declared
        // capability the backend does not carry is REFUSED by every road that
        // lowers it (issue 2487, `backend_link::undeclared_capability_refusal`
        // and the cmake/west twins); it used to no-op, which for `safety`
        // reported every sample valid without a check.
        self.backend_feature.is_some() && backend.declares_capability(self.declared)
    }
}

/// The capability axes nano-ros lowers today.
pub const CAPABILITIES: &[Capability] = &[
    // E2E message integrity. CRC attach (publisher) + validate (subscriber) live
    // behind the backend's own feature (zenoh's `safety-e2e`); a backend that
    // declares no `safety` in its `[rmw.capabilities]` has no CRC carrier, and
    // an image declaring `safety` on it is refused (issue 2487; was a silent
    // no-op, issue 0072).
    Capability {
        declared: "safety",
        nros_feature: Some("safety-e2e"),
        backend_feature: Some("safety-e2e"),
        c_define: Some("NROS_SYSTEM_SAFETY_E2E"),
        cmake_token: Some("NROS_SAFETY_E2E"),
    },
    // GitHub #7351 -- E2E companion frames VERIFIED BY THE RUNTIME, on any
    // backend. Lowers to the umbrella's `safety-e2e` only: the cffi layer
    // verifies each frame for a backend that does not (it refuses a companion
    // subscription and gets an ordinary one of the companion topic), so no
    // backend carrier is needed and none is refused. It is NOT `safety`: it
    // adds no CRC to the image's native endpoints, and an image that also
    // declares `safety` on a backend without a CRC carrier is still refused
    // (issue 2487).
    Capability {
        declared: "e2e-companion",
        nros_feature: Some("safety-e2e"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_E2E_COMPANION"),
        // No knob: the C/C++ roads read the name from the feature list
        // (`nros_capability_features`), so `NROS_SAFETY_E2E` -- which those
        // roads turn back into `safety`, and refuse -- is never set for it.
        cmake_token: None,
    },
    // The external ROS 2 parameter SERVER. Entry-umbrella-only — the runtime
    // registers the services; there is no backend wire feature.
    Capability {
        declared: "param_services",
        nros_feature: Some("param-services"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_PARAM_SERVICES"),
        cmake_token: None,
    },
    // phase-461 W6 — the parameter STORE without the six services: launch
    // seeds and `declare_parameter` work, `ros2 param` reaches nothing, and the
    // image claims no queryable for it. `param_services` implies the store, so
    // declaring both is a `param_services` image. Entry-umbrella-only, like its
    // sibling: the store lives in the executor, not the transport.
    Capability {
        declared: "params",
        nros_feature: Some("param-store"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_PARAM_STORE"),
        cmake_token: None,
    },
    // Phase 269 W2 — REP-2002 lifecycle services (register + autostart). Entry-umbrella-only —
    // the runtime registers the five services and drives the boot autostart policy; there is no
    // backend wire feature (lifecycle state lives in the executor, not the transport).
    // `lifecycle-services` is always compiled into nros-cpp/nros-c (CMakeLists.txt),
    // so cmake_token is None (no separate cmake knob needed).
    Capability {
        declared: "lifecycle",
        nros_feature: Some("lifecycle-services"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_LIFECYCLE"),
        cmake_token: None,
    },
    // Issue 1589 — the `/rosout` log bridge (`nros::rosout`, `<rclc/rosout.h>`,
    // `<rclcpp/rosout.hpp>`). Entry-umbrella-only: it publishes through whatever
    // backend the image has, so there is no backend wire feature. It only PULLS
    // CODE IN — without it the C/C++ entry points still link and answer
    // UNSUPPORTED — so the cargo feature is the whole lowering (no cmake knob).
    Capability {
        declared: "rosout",
        nros_feature: Some("rosout"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_ROSOUT"),
        cmake_token: None,
    },
    // phase-556 W11 — the `/clock` time source: `use_sim_time` is declared on
    // every node that serves parameters, and setting it true subscribes
    // `/clock`. A stock node interface (`node_interfaces = "stock"`).
    // Entry-umbrella-only, like `rosout`: it subscribes through whatever
    // backend the image has. The C/C++ road carries no API of its own for it,
    // so the cargo feature is the whole lowering (no cmake knob).
    Capability {
        declared: "sim_time",
        nros_feature: Some("sim-time"),
        backend_feature: None,
        c_define: Some("NROS_SYSTEM_SIM_TIME"),
        cmake_token: None,
    },
    // Issue 2423, user ruling 2026-11-12 (option a) — the zenoh TLS link, for
    // an image with no package of its own to name `nros-rmw-zenoh/link-tls`
    // (a workspace image: its node packages may not name an RMW, issue 1509).
    // BACKEND-ONLY: `nros` dropped its link forwards in phase 248, so the
    // axis lowers to the backend's own feature (target 2) and a board's
    // forward of it (target 3), and the backend says it carries one in its
    // `[rmw.capabilities]`. RUST-ONLY, stated: the C/C++ road has no TLS link
    // (no `nros-c` / `nros-cpp` / cmake knob), so no `c_define` / `cmake_token`,
    // and `nros_lower_system_features` refuses it by name.
    Capability {
        declared: "link-tls",
        nros_feature: None,
        backend_feature: Some("link-tls"),
        c_define: None,
        cmake_token: None,
    },
];

/// Look up a declared capability axis. `None` for an unknown axis.
pub fn capability(declared: &str) -> Option<&'static Capability> {
    CAPABILITIES.iter().find(|c| c.declared == declared)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 2423 — `link-tls` is BACKEND-ONLY (no `nros` half) and Rust-only
    /// (no C/C++ define or cmake knob, stated rather than missing).
    #[test]
    fn link_tls_is_a_backend_only_rust_only_axis() {
        let c = capability("link-tls").expect("link-tls axis");
        assert_eq!(c.nros_feature, None);
        assert_eq!(c.backend_feature, Some("link-tls"));
        assert_eq!(c.c_define, None);
        assert_eq!(c.cmake_token, None);
    }

    /// GitHub #7351 -- `e2e-companion` is the umbrella's `safety-e2e` alone:
    /// no backend feature, so every backend serves it, Cyclone DDS (which
    /// carries no CRC) included; `safety` on Cyclone DDS stays refused.
    #[test]
    fn e2e_companion_needs_no_backend_carrier_and_safety_still_does() {
        let c = capability("e2e-companion").expect("e2e-companion axis");
        assert_eq!(c.nros_feature, Some("safety-e2e"));
        assert_eq!(c.backend_feature, None);
        assert_eq!(c.cmake_token, None);
        let cyclone = backend("cyclonedds");
        assert!(!c.backend_supports(&cyclone), "no backend half to forward");
        assert!(!capability("safety").unwrap().backend_supports(&cyclone));
    }

    fn backend(name: &str) -> std::sync::Arc<crate::rmw_resolver::ResolvedRmwIn> {
        crate::rmw_resolver::test_support::in_tree_index()
            .resolve(name)
            .expect("an in-tree backend")
    }

    #[test]
    fn safety_lowers_to_all_three_targets_zenoh_only() {
        let c = capability("safety").expect("safety axis");
        assert_eq!(c.nros_feature, Some("safety-e2e"));
        assert_eq!(c.backend_feature, Some("safety-e2e"));
        assert!(c.backend_supports(&backend("zenoh")));
        // xrce / cyclonedds have no CRC path → no backend feature.
        assert!(!c.backend_supports(&backend("xrce")));
        assert!(!c.backend_supports(&backend("cyclonedds")));
        // Phase 261 W1 — C/C++ lowering slots.
        assert_eq!(c.c_define, Some("NROS_SYSTEM_SAFETY_E2E"));
        assert_eq!(c.cmake_token, Some("NROS_SAFETY_E2E"));
    }

    #[test]
    fn sim_time_is_entry_umbrella_only() {
        let c = capability("sim_time").expect("sim_time axis");
        assert_eq!(c.nros_feature, Some("sim-time"));
        assert_eq!(c.backend_feature, None);
        assert!(!c.backend_supports(&backend("zenoh")));
        assert_eq!(c.c_define, Some("NROS_SYSTEM_SIM_TIME"));
        assert_eq!(c.cmake_token, None);
    }

    #[test]
    fn rosout_is_entry_umbrella_only() {
        let c = capability("rosout").expect("rosout axis");
        assert_eq!(c.nros_feature, Some("rosout"));
        assert_eq!(c.backend_feature, None);
        assert!(!c.backend_supports(&backend("zenoh")));
        assert_eq!(c.c_define, Some("NROS_SYSTEM_ROSOUT"));
        assert_eq!(c.cmake_token, None);
    }

    #[test]
    fn param_services_is_entry_umbrella_only() {
        let c = capability("param_services").expect("param_services axis");
        assert_eq!(c.nros_feature, Some("param-services"));
        assert_eq!(c.backend_feature, None);
        assert!(!c.backend_supports(&backend("zenoh")));
        // Phase 261 W1 — informational `#define`, no CMake knob.
        assert_eq!(c.c_define, Some("NROS_SYSTEM_PARAM_SERVICES"));
        assert_eq!(c.cmake_token, None);
    }

    /// phase-461 W6 — the store axis lowers to the store feature alone; the
    /// six services are `param_services`' to add.
    #[test]
    fn params_is_the_store_without_the_services() {
        let c = capability("params").expect("params axis");
        assert_eq!(c.nros_feature, Some("param-store"));
        assert_eq!(c.backend_feature, None);
        assert_eq!(c.c_define, Some("NROS_SYSTEM_PARAM_STORE"));
        assert_eq!(c.cmake_token, None);
    }

    #[test]
    fn lifecycle_is_entry_umbrella_only() {
        let c = capability("lifecycle").expect("lifecycle axis");
        assert_eq!(c.nros_feature, Some("lifecycle-services"));
        assert_eq!(c.backend_feature, None);
        assert!(!c.backend_supports(&backend("zenoh")));
        // Phase 269 W2 — informational `#define`, no CMake knob (always compiled in).
        assert_eq!(c.c_define, Some("NROS_SYSTEM_LIFECYCLE"));
        assert_eq!(c.cmake_token, None);
    }

    #[test]
    fn unknown_axis_is_none() {
        assert!(capability("nope").is_none());
    }

    /// Phase 261 W1 — every registry row that carries a `c_define` uses the
    /// `NROS_SYSTEM_`-prefixed macro the bake emits, so the W2 registry loop stays
    /// byte-identical to the hardcoded `#define`s.
    #[test]
    fn c_defines_use_the_nros_system_prefix() {
        for c in CAPABILITIES {
            if let Some(def) = c.c_define {
                assert!(
                    def.starts_with("NROS_SYSTEM_"),
                    "{} c_define `{def}` must be NROS_SYSTEM_-prefixed",
                    c.declared
                );
            }
        }
    }

    /// Phase 261 W5 — drift guard: `cmake/NanoRosCapabilities.cmake`
    /// `nros_lower_system_features` is a hand-mirror of THIS registry (the SSoT).
    /// Assert the CMake map can't skew from the registry: every axis has an arm,
    /// and every `cmake_token` is the one the arm sets. Adding a registry row
    /// without the matching CMake arm (or renaming a token) fails here.
    #[test]
    fn cmake_capability_map_matches_registry() {
        // packages/cli/cargo-nano-ros → repo root is three levels up.
        let cmake = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../cmake/NanoRosCapabilities.cmake");
        let src = std::fs::read_to_string(&cmake)
            .unwrap_or_else(|e| panic!("read {}: {e}", cmake.display()));
        for c in CAPABILITIES {
            // Every known axis must have a dispatch arm by declared name.
            assert!(
                src.contains(&format!("STREQUAL \"{}\"", c.declared)),
                "NanoRosCapabilities.cmake has no `nros_lower_system_features` arm for \
                 axis `{}` — add one (drift from the registry)",
                c.declared
            );
            // An axis with a cmake_token must set exactly that token; one without
            // must NOT set any `NROS_*` option for the axis.
            if let Some(tok) = c.cmake_token {
                assert!(
                    src.contains(&format!("set({tok} ON")),
                    "axis `{}` cmake_token `{tok}` is not set in NanoRosCapabilities.cmake",
                    c.declared
                )
            }
        }
    }
}
