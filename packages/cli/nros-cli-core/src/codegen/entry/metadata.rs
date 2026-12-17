//! Phase 240.2b (RFC-0043) — `nros-metadata.json` → typed-Entry enrichment.
//!
//! The launch XML carries only `(pkg, exec, name, ns)` per `<node>` — never the
//! C++ component class or its header. The cmake fn `nano_ros_node_register(NAME
//! CLASS [HEADER] …)` records those into `${CMAKE_BINARY_DIR}/nros-metadata.json`
//! (`components[]`). This module reads that file, keys each component by
//! `(pkg, exec)`, and stamps `class_name` / `class_header` onto the matching
//! [`PlanNode`]s so the typed C++ entry pack ([`super::emit::emit_typed`]) can construct the components.
//!
//! Key derivation: RFC-0057 metadata carries an explicit `pkg`
//! (`${PROJECT_NAME}` at the register site) and `exec = name` — that
//! `(pkg, exec)` is exactly the launch-XML `(pkg, exec)`. Pre-0057 metadata
//! has no `pkg` field; those files still key via the retired L.4 convention
//! (`pkg = class.split("::").next()`), kept as a back-compat fallback only.

use std::{collections::HashMap, path::Path};

use eyre::{Result, WrapErr, bail};
use serde::Deserialize;

use super::Plan;

/// One `components[]` entry from `nros-metadata.json` (only the fields the typed
/// Entry needs; the rest — sources/deploy/pkg_dir/lang — are ignored here).
#[derive(Debug, Deserialize)]
struct ComponentMeta {
    name: String,
    /// RFC-0057 (phase-305): explicit pkg written by cmake
    /// (`${PROJECT_NAME}`). Absent in pre-0057 metadata — fallback below.
    #[serde(default)]
    pkg: Option<String>,
    class: String,
    #[serde(default)]
    class_header: Option<String>,
    /// GitHub #6930 -- how the entry constructs a C++ class: absent from its
    /// header, `"factory"` through the factory the class's own translation
    /// unit defines (a registration that names no header).
    #[serde(default)]
    construct: Option<String>,
    /// phase-469 — deserialized as the ENUM, not as a string.
    ///
    /// The wire format does not move: `Language`'s serde repr IS `c` / `cpp` /
    /// `rust`, the three spellings `nano_ros_node_register()` writes — it
    /// `string(TOLOWER)`s the keyword after refusing anything that is not
    /// `C`, `CPP` or `RUST`, so the producer's range and this type's range are
    /// the same set. What moves is the failure: a metadata file naming a
    /// fourth language is now refused HERE, where the file is named, instead
    /// of flowing to `is_c == false` and being emitted as C++.
    #[serde(default)]
    lang: Option<super::Lang>,
    /// Phase 242.4 (RFC-0044) — component shape: `"rclcpp"` (construct-with-
    /// handle IS-A-node) or `"configure"` (RFC-0043 `configure(Node&)`). Absent
    /// ⇒ `"configure"` (back-compat: pre-242 metadata carries no shape).
    #[serde(default)]
    shape: Option<String>,
    /// Phase 269 (W4) — callback group IDs from `nano_ros_node_register(CALLBACK_GROUPS …)`.
    /// Empty for nodes that don't declare groups (single-sched-task; no sched binding).
    #[serde(default)]
    callback_groups: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MetadataDoc {
    #[serde(default)]
    components: Vec<ComponentMeta>,
}

/// `(pkg, exec)` → `(class, class_header)` lookup built from the metadata.
/// Per-component facts the typed emitter needs.
#[derive(Debug, Clone)]
struct ComponentFacts {
    class: String,
    class_header: Option<String>,
    factory: bool,
    lang: Option<super::Lang>,
    shape: Option<String>,
    /// Phase 269 (W4) — callback group IDs from cmake metadata.
    callback_groups: Vec<String>,
}

#[derive(Debug, Default)]
pub struct ComponentIndex {
    by_key: HashMap<(String, String), ComponentFacts>,
}

impl ComponentIndex {
    /// Parse `nros-metadata.json` at `path`.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("read metadata `{}`", path.display()))?;
        Self::parse(&raw).wrap_err_with(|| format!("parse metadata `{}`", path.display()))
    }

    /// Parse metadata JSON from a string (test seam).
    pub fn parse(raw: &str) -> Result<Self> {
        let doc: MetadataDoc = serde_json::from_str(raw).wrap_err("parse metadata JSON")?;
        let mut by_key = HashMap::new();
        for c in doc.components {
            // RFC-0057: explicit pkg preferred; pre-0057 metadata falls back
            // to the retired L.4 class-prefix convention.
            let pkg = match &c.pkg {
                Some(p) if !p.is_empty() => p.clone(),
                _ => {
                    let Some((prefix, _)) = c.class.split_once("::") else {
                        bail!(
                            "metadata component `{}` has neither a `pkg` field nor a \
                             `::`-qualified class `{}` — cannot derive its pkg",
                            c.name,
                            c.class
                        );
                    };
                    prefix.to_string()
                }
            };
            let factory = match c.construct.as_deref() {
                None => false,
                Some("factory") => true,
                Some(other) => bail!(
                    "metadata component `{}` states `construct = \"{other}\"`; the one \
                     construction it may state is `factory`",
                    c.name
                ),
            };
            by_key.insert(
                (pkg, c.name.clone()),
                ComponentFacts {
                    class: c.class.clone(),
                    class_header: c.class_header.clone(),
                    factory,
                    lang: c.lang,
                    shape: c.shape.clone(),
                    callback_groups: c.callback_groups.clone(),
                },
            );
        }
        Ok(Self { by_key })
    }

    /// Look up a component by `(pkg, exec)`.
    fn get(&self, pkg: &str, exec: &str) -> Option<&ComponentFacts> {
        self.by_key.get(&(pkg.to_string(), exec.to_string()))
    }
}

/// Stamp `class_name` / `class_header` onto every [`PlanNode`] from the metadata.
///
/// Errors if any launch node has no matching `(pkg, exec)` component, or a match
/// lacks a `class_header` — the typed emitter needs both, and a silent miss would
/// surface later as a confusing emit error.
pub fn enrich_plan(plan: &mut Plan, index: &ComponentIndex) -> Result<()> {
    for n in &mut plan.nodes {
        let Some(facts) = index.get(&n.pkg, &n.exec) else {
            bail!(
                "typed entry: launch node pkg `{}` exec `{}` has no matching component in \
                 nros-metadata.json — is it declared with nano_ros_node_register(NAME {} CLASS {}::… )? \
                 A Rust node package with no CMakeLists.txt is registered from its bringup's \
                 [[component]] row: add one with pkg = \"{}\", name = \"{}\" and its class.",
                n.pkg,
                n.exec,
                n.exec,
                n.pkg,
                n.pkg,
                n.exec
            );
        };
        n.class_name = Some(facts.class.clone());
        n.lang = facts.lang;
        // Phase 242.4 (RFC-0044) — component shape (construct-with-handle vs
        // configure). Absent in metadata ⇒ `"configure"` (back-compat).
        n.shape = Some(
            facts
                .shape
                .clone()
                .unwrap_or_else(|| "configure".to_string()),
        );
        // Phase 269 (W4) — callback group IDs from cmake metadata.
        n.callback_groups = facts.callback_groups.clone();
        // A C component is constructed via its C-ABI factory + configure seam
        // (mangled on pkg) — the entry never `#include`s a class header for it.
        // A C++ component needs its header to construct the class.
        let is_c = facts.lang == Some(super::Lang::C);
        if !is_c && facts.factory {
            n.class_factory = true;
            n.class_header = None;
        } else if !is_c {
            let Some(header) = &facts.class_header else {
                bail!(
                    "typed entry: C++ component `{}::{}` (pkg `{}`) has no class_header in metadata",
                    n.pkg,
                    n.exec,
                    n.pkg
                );
            };
            n.class_header = Some(header.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::entry::PlanNode;
    use std::path::PathBuf;

    const META: &str = r#"{
      "components": [
        {"name": "talker", "class": "talker_pkg::Talker",
         "class_header": "talker_pkg/Talker.hpp",
         "sources": ["src/Talker.cpp"], "deploy": ["linux"],
         "pkg_dir": "/ws/src/talker_pkg", "lang": "cpp", "shape": "rclcpp"},
        {"name": "listener", "class": "listener_pkg::Listener",
         "class_header": "listener_pkg/Listener.hpp",
         "sources": ["src/Listener.cpp"], "deploy": ["linux"],
         "pkg_dir": "/ws/src/listener_pkg", "lang": "cpp"}
      ],
      "applications": [],
      "deploy_targets": {}
    }"#;

    fn plan(nodes: &[(&str, &str)]) -> Plan {
        Plan {
            board: "linux".into(),
            nodes: nodes
                .iter()
                .map(|(pkg, exec)| PlanNode {
                    pkg: (*pkg).into(),
                    exec: (*exec).into(),
                    name: Some((*exec).into()),
                    namespace: None,
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: None,
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: Vec::new(),
                    sched_context: None,
                    group_tasks: std::collections::BTreeMap::new(),
                    stack_bytes: None,
                })
                .collect(),
            depfile_paths: Vec::new(),
            bringup: "demo_bringup".into(),
            launch_file: PathBuf::from("/tmp/system.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks: Default::default(),
            node_overrides: Vec::new(),
            resolved_sched_tasks: None,
            session: Default::default(),
        }
    }

    #[test]
    fn explicit_pkg_field_wins_over_class_prefix() {
        // RFC-0057: nested upstream namespaces — pkg comes from the explicit
        // metadata field, not the class prefix.
        let meta = r#"{
          "components": [
            {"name": "mrm_emergency_stop_operator",
             "pkg": "autoware_mrm_emergency_stop_operator",
             "class": "autoware::mrm_emergency_stop_operator::MrmEmergencyStopOperator",
             "class_header": "autoware/mrm_emergency_stop_operator/mrm_emergency_stop_operator_core.hpp",
             "sources": [], "deploy": [], "pkg_dir": "/ws", "lang": "cpp",
             "shape": "rclcpp"}
          ],
          "applications": []
        }"#;
        let index = ComponentIndex::parse(meta).unwrap();
        let mut p = plan(&[(
            "autoware_mrm_emergency_stop_operator",
            "mrm_emergency_stop_operator",
        )]);
        enrich_plan(&mut p, &index).unwrap();
        assert_eq!(
            p.nodes[0].class_name.as_deref(),
            Some("autoware::mrm_emergency_stop_operator::MrmEmergencyStopOperator")
        );
    }

    #[test]
    fn pre_0057_metadata_falls_back_to_class_prefix() {
        // META above has no `pkg` fields — keyed via the retired L.4 split.
        let index = ComponentIndex::parse(META).unwrap();
        let mut p = plan(&[("talker_pkg", "talker")]);
        enrich_plan(&mut p, &index).unwrap();
        assert_eq!(p.nodes[0].class_name.as_deref(), Some("talker_pkg::Talker"));
    }

    #[test]
    fn enrich_stamps_class_and_header() {
        let index = ComponentIndex::parse(META).unwrap();
        let mut p = plan(&[("talker_pkg", "talker"), ("listener_pkg", "listener")]);
        enrich_plan(&mut p, &index).unwrap();
        assert_eq!(p.nodes[0].class_name.as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(
            p.nodes[0].class_header.as_deref(),
            Some("talker_pkg/Talker.hpp")
        );
        assert_eq!(
            p.nodes[1].class_name.as_deref(),
            Some("listener_pkg::Listener")
        );
    }

    #[test]
    fn enrich_stamps_shape_rclcpp_and_defaults_configure() {
        // talker carries `"shape": "rclcpp"`; listener omits it → "configure".
        let index = ComponentIndex::parse(META).unwrap();
        let mut p = plan(&[("talker_pkg", "talker"), ("listener_pkg", "listener")]);
        enrich_plan(&mut p, &index).unwrap();
        assert_eq!(p.nodes[0].shape.as_deref(), Some("rclcpp"));
        assert_eq!(p.nodes[1].shape.as_deref(), Some("configure"));
    }

    #[test]
    fn missing_component_errors_with_pkg_exec() {
        let index = ComponentIndex::parse(META).unwrap();
        let mut p = plan(&[("ghost_pkg", "ghost")]);
        let err = enrich_plan(&mut p, &index).unwrap_err().to_string();
        assert!(err.contains("ghost_pkg"), "{err}");
        assert!(err.contains("ghost"), "{err}");
    }

    #[test]
    fn class_without_namespace_is_rejected() {
        let bad = r#"{"components":[{"name":"x","class":"NoNamespace","class_header":"x.hpp"}]}"#;
        let err = ComponentIndex::parse(bad).unwrap_err().to_string();
        assert!(err.contains("neither a `pkg` field"), "{err}");
    }

    #[test]
    fn header_absent_errors() {
        let no_hdr = r#"{"components":[{"name":"talker","class":"talker_pkg::Talker"}]}"#;
        let index = ComponentIndex::parse(no_hdr).unwrap();
        let mut p = plan(&[("talker_pkg", "talker")]);
        let err = enrich_plan(&mut p, &index).unwrap_err().to_string();
        assert!(err.contains("no class_header"), "{err}");
    }

    // GitHub #6930.
    #[test]
    fn a_factory_component_needs_no_header_and_an_unknown_construct_is_refused() {
        let meta = |construct: &str| {
            format!(
                r#"{{"components": [{{"name": "d", "pkg": "p", "class": "a::D",
                   {construct} "lang": "cpp", "shape": "rclcpp"}}]}}"#
            )
        };
        let idx = ComponentIndex::parse(&meta(r#""construct": "factory","#)).unwrap();
        let mut plan = plan(&[("p", "d")]);
        enrich_plan(&mut plan, &idx).unwrap();
        assert!(plan.nodes[0].class_factory);
        assert_eq!(plan.nodes[0].class_header, None);
        let idx = ComponentIndex::parse(&meta("")).unwrap();
        assert!(
            enrich_plan(&mut plan, &idx).is_err(),
            "no header and no factory"
        );
        let e = ComponentIndex::parse(&meta(r#""construct": "heap","#)).unwrap_err();
        assert!(format!("{e:#}").contains("`construct = \"heap\"`"), "{e:#}");
    }
}
