//! Issue 2640 (phase-566) -- the launch values a metadata probe
//! constructs a component with.
//!
//! The probe runs a component's constructor on the host to count what it
//! registers. An rclcpp-shaped node that declares a parameter WITHOUT a default
//! takes its value from the launch (`<param>`, `params_files`), and a probe
//! that hands it none runs the constructor on `T()`: a period of 0, a NaN, a
//! failed probe. A firmware entry seeds every launch value before it builds the
//! node; so does the probe now, from the SAME place:
//!
//! - **D1, the source.** The models the sync just resolved, through
//!   `model_gate::verify` (a refused or stale model is not a seed source), each
//!   node projected by `launch_param_text::baked_params` -- the projection the
//!   firmware entry, `nros::main!` and the planner's record read. One resolve,
//!   one projection: a seed and a baked value cannot disagree.
//! - **D2, which instance.** No instance: no seeds, the probe runs as before.
//!   One instance, or several resolving to EQUAL values: those values. Several
//!   that differ (absent in one counts): GitHub #7683 -- every distinct value
//!   set is a launch VARIANT, probed fully seeded with its own values into
//!   `<component>.variants/<id>.json`, and `<component>.json` is composed from
//!   them. No probe runs a launch-set key on its declaration default (issue
//!   2901's agreed-subset rule is retired).
//! - **D4, freshness.** The seed set's `sha256` digest is a field of the
//!   component's probe key (a variant's sidecar: that variant's own), so editing a parameter file re-probes, and a reader
//!   that recomputes the key (the sizing join) skips a sidecar probed under
//!   other values.
//!
//! `qos_overrides.*` keys are not seeds: they are a QoS table, not declared
//! parameters, and the census records the QoS the code asks for.
//!
//! The Rust cargo harness takes the same seeds (phase-566 W4): one rule for
//! every probe, whichever language built the component.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

/// One model a seed was read from: where, and its content digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedSource {
    pub path: String,
    pub sha256: String,
}

/// One node instance of a component in a resolved model.
#[derive(Clone, Debug)]
struct Instance {
    pkg: String,
    exec: Option<String>,
    plugin: Option<String>,
    fqn: String,
    /// Index into [`SeedModels::sources`].
    source: usize,
    /// The node's launch values, `qos_overrides.*` removed, sorted by name.
    params: Vec<(String, String)>,
}

/// `(pkg, exec, fqn, params)` of one instance, for [`SeedModels::for_test`].
#[cfg(test)]
pub(crate) type TestInstance<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);

/// Every node instance of every model the sync resolved, read once per pass.
#[derive(Clone, Debug, Default)]
pub struct SeedModels {
    sources: Vec<SeedSource>,
    instances: Vec<Instance>,
}

/// One model instance a launch variant serves: the model it is launched in
/// and its fully-qualified node name. Provenance only: never part of a key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServedInstance {
    pub model: String,
    pub instance: String,
}

/// GitHub #7683 (design D1) -- one distinct set of launch values among a
/// component's instances, across every model the sync resolved. Each variant
/// is probed fully seeded with its own values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// The first 12 hex digits of [`Self::digest`] ([`variant_id`]).
    pub id: String,
    /// The values, `qos_overrides.*` removed, in the projection's order.
    pub params: Vec<(String, String)>,
    /// `sha256:<hex>` over this one value set: the probe key's seed field.
    pub digest: String,
    /// The FQNs of the instances that resolve to these values, sorted.
    pub instances: Vec<String>,
    /// The models those instances come from.
    pub sources: Vec<SeedSource>,
    /// Which instance of which model this variant serves, sorted.
    pub serves: Vec<ServedInstance>,
}

/// What the probe of one component is seeded with (D1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seeding {
    /// No launch instance names the component.
    None,
    /// Launch instances name the component, resolving to `variants` (one or
    /// more distinct value sets, sorted by id).
    Seeded {
        /// Every instance's FQN, sorted.
        instances: Vec<String>,
        /// Every model an instance comes from.
        sources: Vec<SeedSource>,
        /// `sha256:<hex>` over EVERY distinct value set: the seed field of
        /// the key `<component>.json` is stamped with. With one variant it is
        /// that variant's own digest.
        digest: String,
        variants: Vec<Variant>,
    },
}

/// The `probe` object a sidecar records (D4): what the probe was seeded with.
///
/// `unseeded` and `partial_seeds` are the records of issue 2901's agreed-subset
/// rule, which GitHub #7683 retired: never written, still READ, so a sidecar
/// committed before the change parses (and reads as stale by its key) rather
/// than failing every reader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum ProbeSeedRecord {
    Seeds {
        instances: Vec<String>,
        sources: Vec<SeedSource>,
        digest: String,
        /// GitHub #7683 -- the launch variant this sidecar is the probe of,
        /// when the component has two or more (`<component>.variants/<id>.json`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variant: Option<String>,
        /// GitHub #7683 -- which model instances the variant serves.
        /// Provenance only: a variant is found by its id, never by this list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        serves: Vec<ServedInstance>,
    },
    /// Retired (issue 2901 / GitHub #7683): read only.
    Unseeded {
        reason: String,
        instances: Vec<String>,
        keys: Vec<String>,
        sources: Vec<SeedSource>,
        digest: String,
    },
    /// Retired (issue 2901 / GitHub #7683): read only.
    PartialSeeds {
        instances: Vec<String>,
        seeded: Vec<String>,
        defaulted: Vec<String>,
        sources: Vec<SeedSource>,
        digest: String,
    },
}

/// The directory the sync writes models into and every reader reads them
/// from: `explicit` (`nros sync --model-dir`), else `NROS_MODEL_DIR`, else
/// `<ws>/build/nros/models` -- the sync's own order.
pub fn models_dir(ws_root: &Path, explicit: Option<&Path>) -> PathBuf {
    explicit
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os("NROS_MODEL_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| ws_root.join("build").join("nros").join("models"))
}

impl SeedModels {
    /// Every `<dir>/<bringup>/*_model.yaml` that `model_gate::verify` admits.
    /// A refused, stale or unreadable model contributes nothing: the sync has
    /// already failed on it, or it is a leftover of a bringup that no longer
    /// resolves it.
    pub fn load(ws_root: &Path, explicit_dir: Option<&Path>) -> Self {
        let dir = models_dir(ws_root, explicit_dir);
        let mut paths: Vec<PathBuf> = Vec::new();
        if let Ok(bringups) = std::fs::read_dir(&dir) {
            for b in bringups.flatten() {
                if let Ok(files) = std::fs::read_dir(b.path()) {
                    paths.extend(files.flatten().map(|e| e.path()).filter(|p| {
                        p.is_file()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.ends_with("_model.yaml"))
                    }));
                }
            }
        }
        paths.sort();
        let mut out = Self::default();
        for path in paths {
            if crate::model_gate::verify(&path, None).is_err() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(model) = crate::orchestration::model_ingest::load_model(&path, None) else {
                continue;
            };
            let shown = path
                .strip_prefix(ws_root)
                .unwrap_or(&path)
                .display()
                .to_string();
            out.sources.push(SeedSource {
                path: shown,
                sha256: format!("{:x}", sha2::Sha256::digest(&bytes)),
            });
            let source = out.sources.len() - 1;
            for (fqn, inst) in &model.structure.nodes {
                let Some(pkg) = inst.pkg.clone() else {
                    continue;
                };
                let params = nros_orchestration_ir::launch_param_text::baked_params(inst, fqn)
                    .into_iter()
                    .filter(|(k, _)| !nros_orchestration_ir::qos_override::is_qos_override(k))
                    .collect();
                out.instances.push(Instance {
                    pkg,
                    exec: nros_orchestration_ir::launch_param_text::instance_executable(inst),
                    plugin: inst.plugin.clone(),
                    fqn: fqn.clone(),
                    source,
                    params,
                });
            }
        }
        out
    }

    /// Models holding one instance per `(pkg, exec, fqn, params)`, all from
    /// one source: for a caller's test of what it does with a seeding.
    #[cfg(test)]
    pub(crate) fn for_test(instances: &[TestInstance<'_>]) -> Self {
        Self {
            sources: vec![SeedSource {
                path: "build/nros/models/b/system_model.yaml".into(),
                sha256: "00".into(),
            }],
            instances: instances
                .iter()
                .map(|(pkg, exec, fqn, params)| Instance {
                    pkg: (*pkg).into(),
                    exec: Some((*exec).into()),
                    plugin: None,
                    fqn: (*fqn).into(),
                    source: 0,
                    params: params
                        .iter()
                        .map(|(k, v)| ((*k).into(), (*v).into()))
                        .collect(),
                })
                .collect(),
        }
    }

    /// D1 for the component `package` registers as `executable` (class
    /// `class`). An instance names it by `(pkg, exec)`, the key every sidecar
    /// consumer matches on, or by its composable `plugin` naming the class.
    pub fn seeding(&self, package: &str, executable: &str, class: Option<&str>) -> Seeding {
        let mine: Vec<&Instance> = self
            .instances
            .iter()
            .filter(|i| {
                i.pkg == package
                    && (i.exec.as_deref() == Some(executable)
                        || (class.is_some() && i.plugin.as_deref() == class))
            })
            .collect();
        if mine.is_empty() {
            return Seeding::None;
        }
        let sources_of = |of: &[&Instance]| -> Vec<SeedSource> {
            let mut idx: Vec<usize> = of.iter().map(|i| i.source).collect();
            idx.sort_unstable();
            idx.dedup();
            idx.iter().map(|&i| self.sources[i].clone()).collect()
        };
        let fqns_of = |of: &[&Instance]| -> Vec<String> {
            let mut v: Vec<String> = of.iter().map(|i| i.fqn.clone()).collect();
            v.sort();
            v.dedup();
            v
        };
        let mut distinct: Vec<&Vec<(String, String)>> = mine.iter().map(|i| &i.params).collect();
        distinct.sort();
        distinct.dedup();
        let digest = seed_set_digest(&distinct);
        let mut variants: Vec<Variant> = distinct
            .iter()
            .map(|params| {
                let of: Vec<&Instance> = mine
                    .iter()
                    .copied()
                    .filter(|i| &i.params == *params)
                    .collect();
                let digest = seed_set_digest(&[*params]);
                let mut serves: Vec<ServedInstance> = of
                    .iter()
                    .map(|i| ServedInstance {
                        model: self.sources[i.source].path.clone(),
                        instance: i.fqn.clone(),
                    })
                    .collect();
                serves.sort();
                serves.dedup();
                Variant {
                    id: id_of_digest(&digest),
                    params: (*params).clone(),
                    digest,
                    instances: fqns_of(&of),
                    sources: sources_of(&of),
                    serves,
                }
            })
            .collect();
        variants.sort_by(|a, b| a.id.cmp(&b.id));
        Seeding::Seeded {
            instances: fqns_of(&mine),
            sources: sources_of(&mine),
            digest,
            variants,
        }
    }
}

impl Seeding {
    /// The seed field of the key `<component>.json` is stamped with (D4):
    /// the digest over every distinct value set, or `None` when no instance
    /// names the component -- the key is then what it was before seeds
    /// existed, so a component nothing launches never re-probes for it.
    pub fn digest(&self) -> Option<&str> {
        match self {
            Seeding::None => None,
            Seeding::Seeded { digest, .. } => Some(digest),
        }
    }

    /// The component's launch variants; empty when nothing launches it.
    pub fn variants(&self) -> &[Variant] {
        match self {
            Seeding::None => &[],
            Seeding::Seeded { variants, .. } => variants,
        }
    }

    /// GitHub #7683 (D2) -- two or more variants: each is probed into
    /// `<component>.variants/<id>.json`, and `<component>.json` is composed
    /// from them.
    pub fn is_split(&self) -> bool {
        self.variants().len() > 1
    }

    /// The `probe` object of `<component>.json`.
    pub fn record(&self) -> Option<ProbeSeedRecord> {
        match self {
            Seeding::None => None,
            Seeding::Seeded {
                instances,
                sources,
                digest,
                ..
            } => Some(ProbeSeedRecord::Seeds {
                instances: instances.clone(),
                sources: sources.clone(),
                digest: digest.clone(),
                variant: None,
                serves: Vec::new(),
            }),
        }
    }
}

impl Variant {
    /// The `probe` object of this variant's own sidecar
    /// (`<component>.variants/<id>.json`): its values' digest, and the model
    /// instances it serves (GitHub #7683 ruling 2), which are no part of any
    /// key.
    pub fn record(&self) -> ProbeSeedRecord {
        ProbeSeedRecord::Seeds {
            instances: self.instances.clone(),
            sources: self.sources.clone(),
            digest: self.digest.clone(),
            variant: Some(self.id.clone()),
            serves: self.serves.clone(),
        }
    }

    /// `<fqn> (<model>)` per instance served, for a diagnostic.
    pub fn served_text(&self) -> String {
        self.serves
            .iter()
            .map(|s| format!("{} ({})", s.instance, s.model))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// GitHub #7683 (D4) -- the launch values of every instance of the component
/// `package` registers as `executable` (class `class`) in ONE model, by the
/// matching rule and projection [`SeedModels::seeding`] applies, keyed by
/// FQN: what a per-image reader picks each instance's variant by.
pub fn model_instance_params(
    model: &ros_launch_manifest_model::SystemModel,
    package: &str,
    executable: &str,
    class: Option<&str>,
) -> Vec<(String, Vec<(String, String)>)> {
    model
        .structure
        .nodes
        .iter()
        .filter(|(_, inst)| {
            inst.pkg.as_deref() == Some(package)
                && (nros_orchestration_ir::launch_param_text::instance_executable(inst).as_deref()
                    == Some(executable)
                    || (class.is_some() && inst.plugin.as_deref() == class))
        })
        .map(|(fqn, inst)| {
            let params = nros_orchestration_ir::launch_param_text::baked_params(inst, fqn)
                .into_iter()
                .filter(|(k, _)| !nros_orchestration_ir::qos_override::is_qos_override(k))
                .collect();
            (fqn.clone(), params)
        })
        .collect()
}

/// GitHub #7683 (D1) -- the id of the launch variant an instance with these
/// launch values belongs to: the first 12 hex digits of the `sha256` over its
/// `key=value` lines, `qos_overrides.*` removed (the projection
/// [`SeedModels::load`] reads). `params` is in the projection's order
/// (`launch_param_text::baked_params`, the plan record's `params`).
pub fn variant_id(params: &[(String, String)]) -> String {
    id_of_digest(&variant_digest(params))
}

/// The `sha256:<hex>` seed digest of the launch variant an instance with
/// these values belongs to: the seed field of its sidecar's key
/// (`metadata_refresh::variant_probe_key`). [`variant_id`] is its first 12
/// hex digits.
pub fn variant_digest(params: &[(String, String)]) -> String {
    let kept: Vec<(String, String)> = params
        .iter()
        .filter(|(k, _)| !nros_orchestration_ir::qos_override::is_qos_override(k))
        .cloned()
        .collect();
    seed_set_digest(&[&kept])
}

/// The 12-hex id of a `sha256:<hex>` digest.
fn id_of_digest(digest: &str) -> String {
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    hex[..hex.len().min(12)].to_string()
}

/// `sha256` over the canonical text of the DISTINCT value maps: each map its
/// `key=text` lines, the maps sorted. A change to any instance's values moves
/// it, including one that makes differing instances agree. Over ONE map it is
/// that variant's digest, so a one-variant component keeps the key it had
/// before variants existed.
fn seed_set_digest(distinct: &[&Vec<(String, String)>]) -> String {
    let mut h = sha2::Sha256::new();
    for map in distinct {
        for (k, v) in map.iter() {
            h.update(k.as_bytes());
            h.update(b"\0");
            h.update(v.as_bytes());
            h.update(b"\n");
        }
        h.update(b"\x1e");
    }
    format!("sha256:{:x}", h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(fqn: &str, exec: &str, params: &[(&str, &str)], source: usize) -> Instance {
        Instance {
            pkg: "ctrl_pkg".into(),
            exec: Some(exec.into()),
            plugin: None,
            fqn: fqn.into(),
            source,
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn models(instances: Vec<Instance>) -> SeedModels {
        SeedModels {
            sources: vec![
                SeedSource {
                    path: "build/nros/models/a/system_model.yaml".into(),
                    sha256: "aa".into(),
                },
                SeedSource {
                    path: "build/nros/models/b/system_model.yaml".into(),
                    sha256: "bb".into(),
                },
            ],
            instances,
        }
    }

    #[test]
    fn a_component_no_launch_names_is_not_seeded() {
        let m = models(vec![inst("/x", "other", &[("p", "1")], 0)]);
        assert_eq!(m.seeding("ctrl_pkg", "controller", None), Seeding::None);
        assert_eq!(Seeding::None.digest(), None);
    }

    #[test]
    fn agreeing_instances_seed_their_values() {
        let m = models(vec![
            inst("/a/controller", "controller", &[("ctrl_period", "0.03")], 0),
            inst("/b/controller", "controller", &[("ctrl_period", "0.03")], 1),
        ]);
        let s = m.seeding("ctrl_pkg", "controller", None);
        assert_eq!(
            s.variants()[0].params,
            [("ctrl_period".to_string(), "0.03".to_string())]
        );
        let Seeding::Seeded {
            instances, sources, ..
        } = &s
        else {
            panic!("{s:?}")
        };
        assert_eq!(instances, &["/a/controller", "/b/controller"]);
        assert_eq!(sources.len(), 2);
        assert!(s.digest().unwrap().starts_with("sha256:"));
    }

    /// GitHub #7683 (D1) -- instances that differ are not reduced to the keys
    /// they share: each distinct value set is a variant of its own, fully
    /// seeded, naming the instances and models it serves. The component-wide
    /// digest still covers every set.
    #[test]
    fn differing_instances_become_one_fully_seeded_variant_each() {
        let m = models(vec![
            inst(
                "/control/controller",
                "controller",
                &[("ctrl_period", "0.03"), ("gain", "1")],
                0,
            ),
            inst(
                "/control/controller",
                "controller",
                &[("ctrl_period", "0.25"), ("gain", "1")],
                1,
            ),
        ]);
        let s = m.seeding("ctrl_pkg", "controller", None);
        assert!(s.is_split(), "{s:?}");
        let v = s.variants();
        assert_eq!(v.len(), 2);
        for variant in v {
            assert_eq!(variant.params.len(), 2, "fully seeded: {variant:?}");
            assert_eq!(variant.id.len(), 12);
            assert!(
                variant
                    .digest
                    .starts_with(&format!("sha256:{}", variant.id)),
                "{variant:?}"
            );
            assert_eq!(variant.serves.len(), 1);
            let Some(ProbeSeedRecord::Seeds {
                variant: Some(id),
                serves,
                ..
            }) = Some(variant.record())
            else {
                panic!("{:?}", variant.record())
            };
            assert_eq!(id, variant.id);
            assert_eq!(serves, variant.serves);
        }
        let slow = v
            .iter()
            .find(|x| x.params.contains(&("ctrl_period".into(), "0.25".into())))
            .expect("the 0.25 variant");
        assert_eq!(
            slow.serves,
            [ServedInstance {
                model: "build/nros/models/b/system_model.yaml".into(),
                instance: "/control/controller".into(),
            }]
        );
        assert_eq!(slow.id, variant_id(&slow.params));
        assert_ne!(s.digest(), Some(v[0].digest.as_str()));
    }

    /// One variant: its digest IS the component-wide one, so the key and the
    /// sidecar of a component launched with agreeing values are what they
    /// were before variants existed.
    #[test]
    fn one_variant_keeps_the_component_digest() {
        let m = models(vec![
            inst("/a/controller", "controller", &[("ctrl_period", "0.03")], 0),
            inst("/b/controller", "controller", &[("ctrl_period", "0.03")], 1),
        ]);
        let s = m.seeding("ctrl_pkg", "controller", None);
        assert!(!s.is_split());
        assert_eq!(s.digest(), Some(s.variants()[0].digest.as_str()));
        let Some(ProbeSeedRecord::Seeds {
            variant, serves, ..
        }) = s.record()
        else {
            panic!()
        };
        assert!(variant.is_none() && serves.is_empty());
        let json = serde_json::to_string(&s.record().unwrap()).unwrap();
        assert!(
            !json.contains("variant") && !json.contains("serves"),
            "{json}"
        );
    }

    /// The id a reader computes from an instance's launch values ignores
    /// `qos_overrides.*`, as the seed projection does.
    #[test]
    fn a_variant_id_ignores_qos_overrides() {
        let plain = vec![("ctrl_period".to_string(), "0.25".to_string())];
        let mut with_qos = plain.clone();
        with_qos.push((
            "qos_overrides./x.publisher.depth".to_string(),
            "5".to_string(),
        ));
        assert_eq!(variant_id(&plain), variant_id(&with_qos));
        assert_ne!(
            variant_id(&plain),
            variant_id(&[("ctrl_period".to_string(), "0.03".to_string())])
        );
    }

    /// A sidecar written under issue 2901's retired records still parses.
    #[test]
    fn a_retired_partial_seeds_record_still_parses() {
        let raw = r#"{"partial_seeds":{"instances":["/a"],"seeded":["x"],"defaulted":["y"],"sources":[],"digest":"sha256:00"}}"#;
        assert!(matches!(
            serde_json::from_str::<ProbeSeedRecord>(raw),
            Ok(ProbeSeedRecord::PartialSeeds { .. })
        ));
    }

    #[test]
    fn the_digest_moves_with_any_value() {
        let one = |v: &str| {
            models(vec![inst("/c", "controller", &[("ctrl_period", v)], 0)])
                .seeding("ctrl_pkg", "controller", None)
                .digest()
                .map(str::to_string)
        };
        assert_eq!(one("0.03"), one("0.03"));
        assert_ne!(one("0.03"), one("0.05"));
    }

    #[test]
    fn a_composable_instance_is_matched_by_its_plugin() {
        let mut i = inst("/c", "Controller", &[("p", "1")], 0);
        i.exec = Some("Controller".into());
        i.plugin = Some("ctrl_pkg::Controller".into());
        let m = models(vec![i]);
        assert!(matches!(
            m.seeding("ctrl_pkg", "controller", Some("ctrl_pkg::Controller")),
            Seeding::Seeded { .. }
        ));
    }
}
