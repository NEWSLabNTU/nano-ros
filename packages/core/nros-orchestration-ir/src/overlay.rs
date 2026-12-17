//! The nano-ros OVERLAY.
//!
//! The SystemModel carries what every realizer reads with the same meaning:
//! topology, the platform-agnostic contract, scheduling. A nano-ros BUILD fact
//! — the capability switches (`[system] features`) and the
//! system-wide `[lifecycle] autostart` default — has no Linux meaning, so it
//! travels beside the model instead, in `nros.toml`, written into the same
//! directory as every model resolved for a bringup.
//!
//! One file per DIRECTORY, not per model: every model in a directory comes
//! from one bringup, and the overlay is a function of that bringup's
//! `system.toml` alone, never of the launch file or its arguments.
//!
//! W1 is ADDITIVE: producers write the overlay and nothing reads it yet. Its
//! content is exactly what rlm's `apply_to_launch` projects into the model
//! (`execution.features`) and what `lifecycle_autostart()` returns, which
//! ~~`overlay_agrees_with_the_model_projection`~~ in nros-cli-core asserted for
//! every tracked `system.toml` — the safety net for W3, where the readers
//! moved. Its successor is `system_toml_readers_agree.rs`'s
//! `the_model_carries_no_switch_and_the_overlay_carries_every_bringups`.
//!
//! No overlay content ⇒ no file, and a stale one is deleted (the sizing model's
//! 2026-10-10 rule, and an earlier lesson: a reader acts on whatever file
//! sits at the path).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The overlay's file name, beside the model.
pub const OVERLAY_FILE: &str = "nros.toml";

/// Overlay schema version. A reader refuses a newer one.
pub const OVERLAY_VERSION: u32 = 4;

/// The resolved nano-ros facts for one bringup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overlay {
    /// The capability switches, in declaration order — the list rlm used to
    /// project as `execution.features`.
    pub features: Vec<String>,
    /// `[lifecycle] autostart`: `none`, `configure` or `active`. An
    /// unrecognised value is dropped, as rlm's `lifecycle_autostart()` drops it.
    pub lifecycle_autostart: Option<String>,
    /// Per-image switches ADDED over [`Self::features`]:
    /// `[image_defaults] features` then `[image.<id>] features`, the same
    /// base-then-specific concatenation the retired ~~`ImageBlock::merged_over`~~
    /// applied.
    /// Only images that add something appear.
    pub images: BTreeMap<String, Vec<String>>,
    /// `[[component]] stack_bytes`: the stack each component's
    /// callbacks need, keyed by the component's `name` (its node's bare
    /// name). A level's derived stack is its largest member's plus the
    /// worker frame (`NROS_LEVEL_STACK_BYTES(member)`). Only components that
    /// state one appear.
    pub component_stacks: BTreeMap<String, u32>,
    /// Version 2 -- `[[bridge]]`: what the RUNTIME creates for a
    /// cross-RMW gateway on the bringup's behalf. No component constructor
    /// creates these entities, so no probe sidecar and no contract row describes
    /// them; the entity inventory sizes them from here. Declaration order.
    pub bridges: Vec<OverlayBridge>,
    /// Version 3 -- `[system] node_interfaces`, the switch
    /// every image falls back to. Read only through
    /// [`crate::node_interfaces::effective_features`] ([`Self::system_features`],
    /// [`Self::features_for_image`]).
    pub node_interfaces: Option<crate::node_interfaces::NodeInterfaces>,
    /// The switch each `[image.<id>]` resolves to from its
    /// own table over `[image_defaults]`. Only images where one of the two
    /// states it appear; the rest fall back to [`Self::node_interfaces`].
    pub image_node_interfaces: BTreeMap<String, crate::node_interfaces::NodeInterfaces>,
    /// Version 4 -- the `framework` each `[image.<id>]` states, from its own
    /// table over `[image_defaults]`, as written (the board resolves an absent
    /// one). Only images where one of the two states it appear. The entry plan
    /// reads it to key an RTIC image's levels the way `nros::main!` does.
    // GitHub #6996: the CLI keyed them on the board alone.
    pub image_frameworks: BTreeMap<String, String>,
}

/// One `[[bridge]]`, reduced to what sizes the image: its name,
/// the topics it forwards (empty = every declared pub/sub topic, the planner's
/// rule), and whether it relays both ways. The session endpoints are not kept:
/// the inventory charges each bridge two nodes, the upper bound of the sessions
/// it can open, so dedup across bridges only ever over-counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlayBridge {
    pub name: String,
    pub topics: Vec<String>,
    pub bidirectional: bool,
    /// The backends its two endpoints bind (`"zenoh:zen"` names `zenoh`; a
    /// bare domain name takes that `[[domain]]`'s `rmw`), in order, deduped.
    /// The image links each of them, beside its own RMW.
    pub rmws: Vec<String>,
}

impl Overlay {
    /// True when the overlay states nothing, so no file is written.
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
            && self.lifecycle_autostart.is_none()
            && self.images.is_empty()
            && self.component_stacks.is_empty()
            && self.bridges.is_empty()
            && self.node_interfaces.is_none()
            && self.image_node_interfaces.is_empty()
            && self.image_frameworks.is_empty()
    }

    /// The switches image `id` builds with: the system list plus whatever the
    /// image adds, first spelling kept, through the node-interface switch that
    /// applies to it.
    pub fn features_for_image(&self, id: &str) -> Vec<String> {
        let image: &[String] = self.images.get(id).map_or(&[], Vec::as_slice);
        // The per-image map already carries the entry's default (issue 2772).
        let switch = crate::node_interfaces::resolve(
            self.image_node_interfaces.get(id).copied(),
            None,
            self.node_interfaces,
            None,
        );
        crate::node_interfaces::image_features(&self.features, image, switch)
    }

    /// The switches the bringup builds with when no image is named: the
    /// system list through `[system] node_interfaces`.
    pub fn system_features(&self) -> Vec<String> {
        crate::node_interfaces::effective_features(&self.features, self.node_interfaces)
    }

    /// Derive the overlay from a bringup's `system.toml` text.
    ///
    /// Lax about every key it does not read, like rlm's parser: validating the
    /// file is the strict `SystemToml` parser's job, not this one's.
    pub fn from_system_toml_str(text: &str, origin: &Path) -> Result<Self, String> {
        let doc: toml::Table =
            toml::from_str(text).map_err(|e| format!("{}: cannot parse: {e}", origin.display()))?;
        let mut features: Vec<String> = Vec::new();
        if let Some(v) = doc
            .get("system")
            .and_then(|s| s.as_table())
            .and_then(|s| s.get("features"))
        {
            let arr = v.as_array().ok_or_else(|| {
                format!(
                    "{}: `[system] features` must be an array of strings",
                    origin.display()
                )
            })?;
            for item in arr {
                let s = item.as_str().ok_or_else(|| {
                    format!(
                        "{}: every `[system] features` element must be a string; found {item}",
                        origin.display()
                    )
                })?;
                features.push(s.to_string());
            }
        }
        // phase-486 W8 — `[param_services]` was sugar for
        // `features = ["param_services"]` and is refused now, as is `[deploy.*]`.
        crate::retired_tables::refuse_retired_tables(&doc, origin)?;
        let lifecycle_autostart = doc
            .get("lifecycle")
            .and_then(|l| l.as_table())
            .and_then(|l| l.get("autostart"))
            .and_then(|a| a.as_str())
            .filter(|a| matches!(*a, "none" | "configure" | "active"))
            .map(str::to_string);
        // phase-486 W2 — per-image switches. A NEW reader of an existing key:
        // `ImageBlock.features` parsed and was read by nothing, so an image
        // stating one was silently built without it. Unknown names are refused
        // here, naming the image — this key has no compatibility to keep.
        let list_at = |t: Option<&toml::Value>, what: &str| -> Result<Vec<String>, String> {
            let Some(v) = t.and_then(|t| t.get("features")) else {
                return Ok(Vec::new());
            };
            let arr = v.as_array().ok_or_else(|| {
                format!(
                    "{}: `{what} features` must be an array of strings",
                    origin.display()
                )
            })?;
            let mut out = Vec::new();
            for item in arr {
                let f = item.as_str().ok_or_else(|| {
                    format!(
                        "{}: every `{what} features` element must be a string",
                        origin.display()
                    )
                })?;
                if crate::leaf_capabilities::axis(f).is_none() {
                    let known: Vec<&str> = crate::leaf_capabilities::LEAF_CAPABILITY_AXES
                        .iter()
                        .map(|a| a.declared)
                        .collect();
                    return Err(format!(
                        "{}: `{what} features` names `{f}`, which is not a capability axis \
                         (known: {})",
                        origin.display(),
                        known.join(", ")
                    ));
                }
                out.push(f.to_string());
            }
            Ok(out)
        };
        let defaults = list_at(doc.get("image_defaults"), "[image_defaults]")?;
        // phase-556 W13 -- `node_interfaces`, most specific table wins.
        let at = |e: String| format!("{}: {e}", origin.display());
        let node_interfaces =
            crate::node_interfaces::from_table(doc.get("system"), "[system]").map_err(at)?;
        let defaults_switch =
            crate::node_interfaces::from_table(doc.get("image_defaults"), "[image_defaults]")
                .map_err(at)?;
        let mut image_node_interfaces = BTreeMap::new();
        let mut image_frameworks = BTreeMap::new();
        let mut images = BTreeMap::new();
        if let Some(tbl) = doc.get("image").and_then(|i| i.as_table()) {
            for (id, block) in tbl {
                let own = crate::node_interfaces::from_table(Some(block), &format!("[image.{id}]"))
                    .map_err(at)?;
                if let Some(fw) = block
                    .get("framework")
                    .or_else(|| doc.get("image_defaults").and_then(|d| d.get("framework")))
                    .and_then(|f| f.as_str())
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                {
                    image_frameworks.insert(id.clone(), fw.to_string());
                }
                // Issue 2772 -- the entry's own default applies only where no
                // table states a switch; `[system]` is held apart (it is
                // `node_interfaces` above), so it is consulted here, not
                // passed.
                let framework = block
                    .get("framework")
                    .or_else(|| doc.get("image_defaults").and_then(|d| d.get("framework")))
                    .and_then(|f| f.as_str())
                    .filter(|_| node_interfaces.is_none());
                let declared: Vec<String> = features
                    .iter()
                    .cloned()
                    .chain(defaults.iter().cloned())
                    .chain(list_at(Some(block), &format!("[image.{id}]"))?)
                    .collect();
                let entry = crate::node_interfaces::entry_default(framework, &declared);
                let mut switch = crate::node_interfaces::resolve(own, defaults_switch, None, entry);
                // A compact-format image gets the stock set without `/rosout`,
                // decided over every table (`[system]` included), so the one
                // resolved switch is what the overlay records.
                let knob_table = |t: Option<&toml::Value>, what: &str| {
                    t.and_then(|t| t.get("knobs"))
                        .and_then(|k| k.as_table())
                        .map(|k| crate::leaf_system::flatten_knobs(k, what))
                        .transpose()
                        .map(Option::unwrap_or_default)
                };
                let mut knobs = knob_table(doc.get("image_defaults"), "[image_defaults.knobs]")?;
                knobs.extend(knob_table(Some(block), &format!("[image.{id}.knobs]"))?);
                let resolved = switch.or(node_interfaces);
                let compact = crate::node_interfaces::compact_log_default(
                    resolved,
                    &declared,
                    crate::node_interfaces::states_compact_log(&knobs),
                );
                if compact != resolved {
                    switch = compact;
                }
                if let Some(sw) = switch {
                    image_node_interfaces.insert(id.clone(), sw);
                }
                let mut add = defaults.clone();
                for f in list_at(Some(block), &format!("[image.{id}]"))? {
                    if !add.contains(&f) {
                        add.push(f);
                    }
                }
                add.retain(|f| !features.contains(f));
                if !add.is_empty() {
                    images.insert(id.clone(), add);
                }
            }
        }
        // Issue 2019 -- `[[component]] stack_bytes`, keyed by `name`.
        let mut component_stacks = BTreeMap::new();
        if let Some(rows) = doc.get("component").and_then(|c| c.as_array()) {
            for row in rows {
                let Some(v) = row.get("stack_bytes") else {
                    continue;
                };
                let name = row.get("name").and_then(|n| n.as_str()).ok_or_else(|| {
                    format!(
                        "{}: a `[[component]]` stating `stack_bytes` must have a `name`",
                        origin.display()
                    )
                })?;
                let bytes = v
                    .as_integer()
                    .filter(|b| *b > 0 && *b <= i64::from(u32::MAX))
                    .ok_or_else(|| {
                        format!(
                            "{}: `[[component]] {name}` `stack_bytes` must be a positive \
                             integer of at most {} bytes",
                            origin.display(),
                            u32::MAX
                        )
                    })?;
                component_stacks.insert(name.to_string(), bytes as u32);
            }
        }
        // Issue 2076 -- `[[bridge]]`, the runtime's own gateway entities.
        let mut bridges = Vec::new();
        if let Some(rows) = doc.get("bridge").and_then(|b| b.as_array()) {
            for (i, row) in rows.iter().enumerate() {
                let mut b = bridge_from_table(row, i, origin)?;
                // `from`/`to` name the backend directly (`zenoh:zen`) or a
                // `[[domain]]`, whose `rmw` it is -- the planner's rule
                // (`resolve_bridge_endpoint`).
                let domain_rmw = |name: &str| -> Option<String> {
                    doc.get("domain")?.as_array()?.iter().find_map(|d| {
                        (d.get("name")?.as_str()? == name)
                            .then(|| d.get("rmw")?.as_str().map(str::to_string))
                            .flatten()
                    })
                };
                for key in ["from", "to"] {
                    let Some(ep) = row.get(key).and_then(|e| e.as_str()) else {
                        continue;
                    };
                    let rmw = match ep.split_once(':') {
                        Some((rmw, _)) => Some(rmw.to_string()),
                        None => domain_rmw(ep),
                    };
                    if let Some(rmw) = rmw.filter(|r| !r.is_empty())
                        && !b.rmws.contains(&rmw)
                    {
                        b.rmws.push(rmw);
                    }
                }
                bridges.push(b);
            }
        }
        Ok(Self {
            features,
            lifecycle_autostart,
            images,
            component_stacks,
            bridges,
            node_interfaces,
            image_node_interfaces,
            image_frameworks,
        })
    }

    /// Derive the overlay from a `system.toml` on disk.
    pub fn from_system_toml(path: &Path) -> Result<Self, String> {
        let text = nros_system_include::read_to_string(path)
            .map_err(|e| format!("{}: cannot read: {e}", path.display()))?;
        Self::from_system_toml_str(&text, path)
    }

    /// The file's text. Deterministic, so write-if-changed is byte-exact.
    pub fn render(&self) -> String {
        let mut out = String::new();
        // phase-486.
        out.push_str(
            "# Written by nros. The nano-ros facts that do not belong in\n\
             # the SystemModel beside it — do not edit; re-run `nros configure`.\n",
        );
        out.push_str(&format!("[meta]\nversion = {OVERLAY_VERSION}\n"));
        if !self.features.is_empty() || self.node_interfaces.is_some() {
            out.push_str("\n[system]\n");
        }
        if !self.features.is_empty() {
            let items: Vec<String> = self.features.iter().map(|f| format!("{f:?}")).collect();
            out.push_str(&format!("features = [{}]\n", items.join(", ")));
        }
        if let Some(sw) = self.node_interfaces {
            out.push_str(&format!(
                "{} = {}\n",
                crate::node_interfaces::KEY,
                sw.to_toml()
            ));
        }
        if let Some(a) = &self.lifecycle_autostart {
            out.push_str(&format!("\n[lifecycle]\nautostart = {a:?}\n"));
        }
        let ids: std::collections::BTreeSet<&String> = self
            .images
            .keys()
            .chain(self.image_node_interfaces.keys())
            .chain(self.image_frameworks.keys())
            .collect();
        for id in ids {
            out.push_str(&format!("\n[image.{id:?}]\n"));
            if let Some(feats) = self.images.get(id) {
                let items: Vec<String> = feats.iter().map(|f| format!("{f:?}")).collect();
                out.push_str(&format!("features = [{}]\n", items.join(", ")));
            }
            if let Some(sw) = self.image_node_interfaces.get(id) {
                out.push_str(&format!(
                    "{} = {}\n",
                    crate::node_interfaces::KEY,
                    sw.to_toml()
                ));
            }
            if let Some(fw) = self.image_frameworks.get(id) {
                out.push_str(&format!("framework = {fw:?}\n"));
            }
        }
        for (name, bytes) in &self.component_stacks {
            out.push_str(&format!("\n[component.{name:?}]\nstack_bytes = {bytes}\n"));
        }
        for b in &self.bridges {
            let list = |v: &[String]| -> String {
                v.iter()
                    .map(|t| format!("{t:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push_str(&format!(
                "\n[[bridge]]\nname = {:?}\ntopics = [{}]\nbidirectional = {}\nrmws = [{}]\n",
                b.name,
                list(&b.topics),
                b.bidirectional,
                list(&b.rmws)
            ));
        }
        out
    }

    /// Parse a written overlay. Refuses a newer schema and unknown keys: this
    /// file is ours, so anything unexpected in it is a defect, not a choice.
    pub fn parse(text: &str, origin: &Path) -> Result<Self, String> {
        let doc: toml::Table =
            toml::from_str(text).map_err(|e| format!("{}: cannot parse: {e}", origin.display()))?;
        for k in doc.keys() {
            if !matches!(
                k.as_str(),
                "meta" | "system" | "lifecycle" | "image" | "component" | "bridge"
            ) {
                return Err(format!(
                    "{}: unknown overlay table `[{k}]`",
                    origin.display()
                ));
            }
        }
        let version = doc
            .get("meta")
            .and_then(|m| m.get("version"))
            .and_then(|v| v.as_integer())
            .ok_or_else(|| format!("{}: overlay has no `[meta] version`", origin.display()))?;
        if version > i64::from(OVERLAY_VERSION) {
            return Err(format!(
                "{}: overlay version {version} is newer than this nros reads ({OVERLAY_VERSION}); \
                 update nros",
                origin.display()
            ));
        }
        let features = doc
            .get("system")
            .and_then(|s| s.get("features"))
            .and_then(|f| f.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let lifecycle_autostart = doc
            .get("lifecycle")
            .and_then(|l| l.get("autostart"))
            .and_then(|a| a.as_str())
            .map(str::to_string);
        let at = |e: String| format!("{}: {e}", origin.display());
        let node_interfaces =
            crate::node_interfaces::from_table(doc.get("system"), "[system]").map_err(at)?;
        let mut image_node_interfaces = BTreeMap::new();
        let mut image_frameworks = BTreeMap::new();
        let mut images = BTreeMap::new();
        if let Some(tbl) = doc.get("image").and_then(|i| i.as_table()) {
            for (id, block) in tbl {
                if let Some(fw) = block.get("framework").and_then(|f| f.as_str()) {
                    image_frameworks.insert(id.clone(), fw.to_string());
                }
                if let Some(sw) =
                    crate::node_interfaces::from_table(Some(block), &format!("[image.{id}]"))
                        .map_err(at)?
                {
                    image_node_interfaces.insert(id.clone(), sw);
                }
                if block.get("features").is_none() {
                    continue;
                }
                let feats: Vec<String> = block
                    .get("features")
                    .and_then(|f| f.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                images.insert(id.clone(), feats);
            }
        }
        let mut component_stacks = BTreeMap::new();
        if let Some(tbl) = doc.get("component").and_then(|c| c.as_table()) {
            for (name, block) in tbl {
                let bytes = block
                    .get("stack_bytes")
                    .and_then(|b| b.as_integer())
                    .and_then(|b| u32::try_from(b).ok())
                    .ok_or_else(|| {
                        format!(
                            "{}: `[component.{name:?}]` needs an integer `stack_bytes`",
                            origin.display()
                        )
                    })?;
                component_stacks.insert(name.clone(), bytes);
            }
        }
        let mut bridges = Vec::new();
        if let Some(rows) = doc.get("bridge").and_then(|b| b.as_array()) {
            for (i, row) in rows.iter().enumerate() {
                let mut b = bridge_from_table(row, i, origin)?;
                b.rmws = row
                    .get("rmws")
                    .and_then(|r| r.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                bridges.push(b);
            }
        }
        Ok(Self {
            features,
            lifecycle_autostart,
            images,
            component_stacks,
            bridges,
            node_interfaces,
            image_node_interfaces,
            image_frameworks,
        })
    }
}

/// Issue 2076 -- read one `[[bridge]]` table, from `system.toml` or from a
/// written overlay (the same three keys; `system.toml`'s `from`/`to` are not
/// read here).
fn bridge_from_table(row: &toml::Value, i: usize, origin: &Path) -> Result<OverlayBridge, String> {
    let name = row
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("bridge{i}"));
    let topics = match row.get("topics") {
        None => Vec::new(),
        Some(v) => v
            .as_array()
            .ok_or_else(|| {
                format!(
                    "{}: `[[bridge]] {name}` `topics` must be an array of strings",
                    origin.display()
                )
            })?
            .iter()
            .map(|t| {
                t.as_str().map(str::to_string).ok_or_else(|| {
                    format!(
                        "{}: every `[[bridge]] {name}` topic must be a string",
                        origin.display()
                    )
                })
            })
            .collect::<Result<_, _>>()?,
    };
    let bidirectional = row
        .get("bidirectional")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    Ok(OverlayBridge {
        name,
        topics,
        bidirectional,
        rmws: Vec::new(),
    })
}

/// Where the overlay for `model_path` lives: beside it.
pub fn overlay_path_for_model(model_path: &Path) -> PathBuf {
    model_path
        .parent()
        .map(|d| d.join(OVERLAY_FILE))
        .unwrap_or_else(|| PathBuf::from(OVERLAY_FILE))
}

/// Write (or delete) the overlay for the bringup whose `system.toml` is
/// `system_toml`, beside `model_path`.
///
/// Write-if-changed: rewriting identical bytes would bump the mtime, and a
/// consumer that registers the overlay as a build input would then rebuild
/// forever (the `ensure_model` freshness lesson). An empty overlay deletes a
/// stale file. Returns the path when a file now exists.
pub fn write_beside(model_path: &Path, system_toml: &Path) -> Result<Option<PathBuf>, String> {
    let overlay = Overlay::from_system_toml(system_toml)?;
    let path = overlay_path_for_model(model_path);
    if overlay.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "{}: cannot remove stale overlay: {e}",
                    path.display()
                ));
            }
        }
        return Ok(None);
    }
    let text = overlay.render();
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, &text)
            .map_err(|e| format!("{}: cannot write: {e}", path.display()))?;
    }
    Ok(Some(path))
}

/// A resolved model and the overlay beside it, read together.
///
/// Every nano-ros reader of a build switch or of the lifecycle default reads
/// [`Self::overlay`], never `model.execution.features` (gated by
/// `check-launch-model-boundary`). Derefs to the model, so topology,
/// contracts and scheduling read exactly as before.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedModel {
    pub model: ros_launch_manifest_model::SystemModel,
    pub overlay: Overlay,
    /// The `[image.<id>]` this model was loaded FOR, which every switch reader
    /// ([`Self::features`]) answers for. One model file serves every image of
    /// a bringup that resolves the same launch, so the image is a fact of the
    /// LOAD, stated by whoever opened the model. `None`: the reader names no
    /// image, and the system list answers.
    // Issue 2700: a producer that sized or built one image from the system list
    // ignored that image's own `features` and `node_interfaces`.
    pub image: Option<String>,
}

impl std::ops::Deref for LoadedModel {
    type Target = ros_launch_manifest_model::SystemModel;
    fn deref(&self) -> &Self::Target {
        &self.model
    }
}

impl LoadedModel {
    /// A model with no overlay: a bringup that states no nano-ros facts.
    pub fn bare(model: ros_launch_manifest_model::SystemModel) -> Self {
        Self {
            model,
            overlay: Overlay::default(),
            image: None,
        }
    }

    /// Model YAML in the shape an rlm before `v0.1.55` wrote, paired with the
    /// overlay `nros sync` would have written for it: the switches projected
    /// into `execution: features:` move into the overlay. rlm deleted the
    /// typed field, so they are read from the text by
    /// [`legacy_projected_features`].
    ///
    /// For TESTS whose fixtures are model YAML written in the old shape. No
    /// production path uses it: a real model always has its overlay beside it.
    pub fn from_legacy_yaml(yaml: &str) -> Result<Self, String> {
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(yaml)
            .map_err(|e| format!("load SystemModel: {e}"))?;
        let overlay = Overlay {
            features: legacy_projected_features(yaml),
            ..Overlay::default()
        };
        Ok(Self {
            model,
            overlay,
            image: None,
        })
    }

    /// Read the model at `path` and the overlay beside it, for `image`.
    pub fn load(path: &Path, image: Option<&str>) -> Result<Self, String> {
        let yaml = std::fs::read_to_string(path)
            .map_err(|e| format!("read SystemModel {}: {e}", path.display()))?;
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml)
            .map_err(|e| format!("load SystemModel {}: {e}", path.display()))?;
        Self::with_overlay_beside(model, path, image)
    }

    /// Pair an already-parsed `model` with the overlay beside `model_path`,
    /// for `image` (see [`Self::image`]).
    pub fn with_overlay_beside(
        model: ros_launch_manifest_model::SystemModel,
        model_path: &Path,
        image: Option<&str>,
    ) -> Result<Self, String> {
        let overlay = load_beside(model_path)?;
        Ok(Self {
            model,
            overlay,
            image: image.map(str::to_string),
        })
    }

    /// This model, read for `image` instead (see [`Self::image`]).
    #[must_use]
    pub fn for_image(mut self, image: Option<&str>) -> Self {
        self.image = image.map(str::to_string);
        self
    }

    /// The capability switches of the image this model was loaded for: the
    /// overlay's system list plus what that image adds, through the switch
    /// that applies to it. No image = the system list alone.
    pub fn features(&self) -> Vec<String> {
        match self.image.as_deref() {
            Some(id) => self.overlay.features_for_image(id),
            None => self.overlay.system_features(),
        }
    }

    /// The image's managed nodes and each one's boot transition —
    /// [`managed_nodes`].
    pub fn managed_nodes(&self) -> Vec<ManagedNode> {
        managed_nodes(&self.model, &self.overlay)
    }

    /// The image's lifecycle boot transition — [`reduce_lifecycle_autostart`].
    pub fn lifecycle_autostart(
        &self,
    ) -> Result<Option<ros_launch_manifest_model::Autostart>, String> {
        reduce_lifecycle_autostart(&self.model, &self.overlay)
    }
}

/// Read the overlay beside `model_path`.
///
/// Absent file ⇒ an empty overlay: the bringup states no nano-ros facts. The
/// one exception is a model that still CARRIES build switches — written by an
/// `nros` from before the overlay existed, or by an rlm that still projected them —
/// with no overlay beside it. Reading "no switches" there would silently
/// build the image without them, so it is refused, naming the fix.
///
/// The question is asked of the model FILE, not of a parsed
/// `SystemModel`: rlm deleted the typed `execution.features` field at
/// that point, so a typed model can no longer say whether an old writer
/// put switches there. [`legacy_projected_features`] reads the raw key.
pub fn load_beside(model_path: &Path) -> Result<Overlay, String> {
    let path = overlay_path_for_model(model_path);
    match std::fs::read_to_string(&path) {
        Ok(text) => Overlay::parse(&text, &path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let legacy = std::fs::read_to_string(model_path)
                .map(|t| legacy_projected_features(&t))
                .unwrap_or_default();
            if legacy.is_empty() {
                Ok(Overlay::default())
            } else {
                Err(format!(
                    // phase-486
                    "{}: this model carries capability switches ({}) but no `{OVERLAY_FILE}` \
                     sits beside it. nano-ros reads its switches from that overlay; \
                     re-run `nros configure` to write it.",
                    model_path.display(),
                    legacy.join(", ")
                ))
            }
        }
        Err(e) => Err(format!("{}: cannot read: {e}", path.display())),
    }
}

/// The capability switches an older writer projected into a model's
/// `execution: features:` key (rlm before `v0.1.55`), read from the YAML
/// text. Empty for any model written since, and for text that is not a
/// model at all — the caller's own parse reports that.
#[must_use]
pub fn legacy_projected_features(model_yaml: &str) -> Vec<String> {
    // Field names differ from the YAML keys on purpose: this is the one
    // reader of the retired key, and `check-launch-model-boundary` refuses
    // the typed spelling anywhere in the tree.
    #[derive(serde::Deserialize, Default)]
    struct Doc {
        #[serde(default, rename = "execution")]
        exec: Exec,
    }
    #[derive(serde::Deserialize, Default)]
    struct Exec {
        #[serde(default, rename = "features")]
        switches: Vec<String>,
    }
    serde_yaml_ng::from_str::<Doc>(model_yaml)
        .map(|d| d.exec.switches)
        .unwrap_or_default()
}

/// Does the image this model was resolved for run `fqn`?
///
/// `execution.deploy` is a placement map: a node in it is placed, and a node
/// absent from a NON-EMPTY map was placed elsewhere (`[host.*]` with
/// `nodes = [..]`). An empty map places nothing, so every node runs. The
/// board-slice rule that also read `Deploy.target` is gone (no tracked
/// producer, no other reader; rlm stopped writing it).
pub fn placed_here(model: &ros_launch_manifest_model::SystemModel, fqn: &str) -> bool {
    model.execution.deploy.is_empty() || model.execution.deploy.contains_key(fqn)
}

/// Split a node FQN into `(namespace, name)`: the name is the last segment,
/// the namespace everything before it without its trailing `/`, and `/` when
/// that is empty. The one split every entry road names a node by.
pub fn split_fqn(fqn: &str) -> (String, String) {
    let name = fqn.rsplit('/').next().unwrap_or(fqn);
    let ns = fqn[..fqn.len() - name.len()].trim_end_matches('/');
    let ns = if ns.is_empty() { "/" } else { ns };
    (ns.to_string(), name.to_string())
}

/// One managed node of an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedNode {
    /// The model's node key.
    pub fqn: String,
    /// The namespace the node is created at (`/` for the root).
    pub namespace: String,
    /// The node's final name.
    pub name: String,
    /// Its boot transition: the node's own
    /// `lifecycle_autostart`, else the overlay's `[lifecycle] autostart`,
    /// else `None`.
    pub autostart: Option<ros_launch_manifest_model::Autostart>,
}

impl ManagedNode {
    /// The autostart as the runtime encodes it: 0 none, 1 configure, 2 active.
    pub fn autostart_code(&self) -> u8 {
        autostart_code(self.autostart)
    }
}

/// The runtime encoding of an autostart level: 0 none (or unset),
/// 1 configure, 2 active.
pub fn autostart_code(a: Option<ros_launch_manifest_model::Autostart>) -> u8 {
    use ros_launch_manifest_model::Autostart;
    match a {
        None | Some(Autostart::None) => 0,
        Some(Autostart::Configure) => 1,
        Some(Autostart::Active) => 2,
    }
}

/// The overlay's `[lifecycle] autostart`, typed. An unrecognised value was
/// already dropped when the overlay was read.
fn overlay_autostart(overlay: &Overlay) -> Option<ros_launch_manifest_model::Autostart> {
    use ros_launch_manifest_model::Autostart;
    match overlay.lifecycle_autostart.as_deref() {
        Some("none") => Some(Autostart::None),
        Some("configure") => Some(Autostart::Configure),
        Some("active") => Some(Autostart::Active),
        _ => None,
    }
}

/// The managed nodes this image runs, in
/// launch declaration order.
///
/// A node is managed when the resolved model marks it (`lifecycle: true`,
/// from a launch `<lifecycle_node>` / `LifecycleNode(...)` or a contract's
/// `lifecycle: true`), and the image runs it when [`placed_here`] says so.
/// Each takes its OWN autostart; the overlay's `[lifecycle] autostart` fills
/// only the nodes that leave theirs unset. Two nodes stating different
/// values is not a conflict: each machine boots on its own.
pub fn managed_nodes(
    model: &ros_launch_manifest_model::SystemModel,
    overlay: &Overlay,
) -> Vec<ManagedNode> {
    let default = overlay_autostart(overlay);
    model
        .structure
        .nodes
        .iter()
        .filter(|(fqn, n)| n.lifecycle && placed_here(model, fqn))
        .map(|(fqn, n)| {
            let (namespace, name) = split_fqn(fqn);
            ManagedNode {
                fqn: fqn.clone(),
                namespace,
                name,
                autostart: n.lifecycle_autostart.or(default),
            }
        })
        .collect()
}

/// ONE lifecycle boot transition per image.
///
/// Per-node lifecycle retires this rule: each managed node now takes its own value
/// ([`managed_nodes`]). It stays until it is retired formally, for
/// readers that still size or describe the image by one value.
///
/// The runtime has one executor-wide autostart, while the model states it per
/// node. Three readers used to take the first node's value. The rule now:
/// - every node that states a value agrees, and that value wins;
/// - if none states one, the overlay's `[lifecycle] autostart` applies;
/// - if two disagree, refuse, naming both.
pub fn reduce_lifecycle_autostart(
    model: &ros_launch_manifest_model::SystemModel,
    overlay: &Overlay,
) -> Result<Option<ros_launch_manifest_model::Autostart>, String> {
    use ros_launch_manifest_model::Autostart;
    let mut first: Option<(&str, Autostart)> = None;
    for (fqn, n) in &model.structure.nodes {
        let Some(a) = n.lifecycle_autostart else {
            continue;
        };
        match first {
            None => first = Some((fqn.as_str(), a)),
            Some((f0, a0)) if a0 != a => {
                return Err(format!(
                    "lifecycle autostart disagrees within one image: `{f0}` states {a0:?}, \
                     `{fqn}` states {a:?}. The runtime has one executor-wide boot transition; \
                     make the launch file (or contract) state one value."
                ));
            }
            Some(_) => {}
        }
    }
    if let Some((_, a)) = first {
        return Ok(Some(a));
    }
    Ok(match overlay.lifecycle_autostart.as_deref() {
        Some("none") => Some(Autostart::None),
        Some("configure") => Some(Autostart::Configure),
        Some("active") => Some(Autostart::Active),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(text: &str) -> Overlay {
        Overlay::from_system_toml_str(text, Path::new("system.toml")).unwrap()
    }

    #[test]
    fn a_bringup_with_no_switches_states_nothing() {
        assert!(o("[system]\nname = \"t\"\nrmw = \"zenoh\"\n").is_empty());
    }

    // ---- phase-556 W13: the node-interface switch on the model road -------

    /// (a) A bringup that states no switch gets the stock set on every
    /// image (the default), and `none` gives it back.
    #[test]
    fn a_featureless_bringup_gets_the_stock_node_interfaces_by_default() {
        let ov = o("[system]\nname = \"t\"\n[image.a]\nboard = \"linux\"\n");
        assert!(ov.is_empty());
        assert_eq!(
            ov.system_features(),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert_eq!(
            ov.features_for_image("a"),
            vec!["param_services", "rosout", "sim_time"]
        );
        let off =
            o("[system]\nname = \"t\"\n[image.a]\nboard = \"linux\"\nnode_interfaces = \"none\"\n");
        assert!(off.features_for_image("a").is_empty());
        let back = Overlay::parse(&off.render(), Path::new("nros.toml")).unwrap();
        assert!(back.features_for_image("a").is_empty());
    }

    /// GitHub #6996 -- each image's stated framework, its own over
    /// `[image_defaults]`, reaches the overlay and survives the file.
    #[test]
    fn an_images_stated_framework_reaches_the_overlay_and_round_trips() {
        let ov = o(
            "[system]\nname = \"t\"\n[image_defaults]\nframework = \"owned-spin\"\n\
                    [image.a]\nboard = \"linux\"\n\
                    [image.r]\nboard = \"mps2-an385-baremetal\"\nframework = \"rtic\"\n",
        );
        assert_eq!(
            ov.image_frameworks.get("r").map(String::as_str),
            Some("rtic")
        );
        assert_eq!(
            ov.image_frameworks.get("a").map(String::as_str),
            Some("owned-spin")
        );
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert_eq!(back, ov);
        let none = o("[system]\nname = \"t\"\n[image.a]\nboard = \"linux\"\n");
        assert!(none.image_frameworks.is_empty());
    }

    /// Issue 2772 -- an RTIC image, whose entry registers none of the
    /// runtime's node services, gets no stock set unless a table states one,
    /// and the overlay file carries that to the macro. A `[system]` switch
    /// still applies to it.
    #[test]
    fn an_rtic_image_gets_no_stock_set_unless_one_is_stated() {
        let ov = o("[system]\nname = \"t\"\n[image.a]\nboard = \"linux\"\n\
                    [image.r]\nboard = \"x\"\nframework = \"rtic\"\n");
        assert_eq!(
            ov.features_for_image("a"),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert!(ov.features_for_image("r").is_empty());
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert!(back.features_for_image("r").is_empty());
        let via_defaults = o(
            "[system]\nname = \"t\"\n[image_defaults]\nframework = \"rtic\"\n\
                              [image.r]\nboard = \"x\"\n",
        );
        assert!(via_defaults.features_for_image("r").is_empty());
        let stated = o("[system]\nname = \"t\"\nnode_interfaces = \"stock\"\n\
                        [image.r]\nboard = \"x\"\nframework = \"rtic\"\n");
        assert_eq!(
            stated.features_for_image("r"),
            vec!["param_services", "rosout", "sim_time"]
        );
    }

    /// A compact-format image gets the stock set without `/rosout`, whichever
    /// table states the format or the switch, and the overlay file carries
    /// that to every reader; an image that names `rosout` keeps it, for
    /// `nros-log` to refuse.
    #[test]
    fn a_compact_image_gets_the_stock_set_without_rosout() {
        let compact = "[image.a.knobs.log]\nformat = \"compact\"\n";
        for text in [
            format!("[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\n{compact}"),
            format!(
                "[system]\nname = \"t\"\nnode_interfaces = \"stock\"\n\
                 [image.a]\nboard = \"x\"\n{compact}"
            ),
            "[system]\nname = \"t\"\n[image_defaults.knobs.log]\nformat = \"compact\"\n\
             [image.a]\nboard = \"x\"\n"
                .to_string(),
        ] {
            let ov = o(&text);
            assert_eq!(
                ov.features_for_image("a"),
                vec!["param_services", "sim_time"],
                "{text}"
            );
            let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
            assert_eq!(
                back.features_for_image("a"),
                vec!["param_services", "sim_time"],
                "{text}"
            );
        }
        let named = o(&format!(
            "[system]\nname = \"t\"\nfeatures = [\"rosout\"]\n[image.a]\nboard = \"x\"\n{compact}"
        ));
        assert_eq!(
            named.features_for_image("a"),
            vec!["rosout", "param_services", "sim_time"]
        );
        let none = o(&format!(
            "[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\nnode_interfaces = \"none\"\n{compact}"
        ));
        assert!(none.features_for_image("a").is_empty());
        let text = o("[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\n\
                      [image.a.knobs.log]\nformat = \"text\"\n");
        assert_eq!(
            text.features_for_image("a"),
            vec!["param_services", "rosout", "sim_time"]
        );
    }

    /// (b) `stock` yields the stock set, at every level it can be stated.
    #[test]
    fn stock_yields_the_parameter_services_and_rosout() {
        for text in [
            "[system]\nname = \"t\"\nnode_interfaces = \"stock\"\n[image.a]\nboard = \"x\"\n",
            "[system]\nname = \"t\"\n[image_defaults]\nnode_interfaces = \"stock\"\n\
             [image.a]\nboard = \"x\"\n",
            "[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\nnode_interfaces = \"stock\"\n",
        ] {
            let ov = o(text);
            assert_eq!(
                ov.features_for_image("a"),
                vec!["param_services", "rosout", "sim_time"],
                "{text}"
            );
            // And it survives the file `nros sync` writes beside the model.
            let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
            assert_eq!(back, ov, "{text}");
            assert_eq!(
                back.features_for_image("a"),
                vec!["param_services", "rosout", "sim_time"]
            );
        }
    }

    /// (c) `none` removes a stock axis a broader table declared.
    #[test]
    fn none_removes_what_the_system_declared() {
        let ov = o(
            "[system]\nname = \"t\"\nfeatures = [\"param_services\", \"rosout\", \
                    \"lifecycle\"]\n[image.mcu]\nboard = \"x\"\nnode_interfaces = \"none\"\n\
                    [image.host]\nboard = \"linux\"\n",
        );
        assert_eq!(ov.features_for_image("mcu"), vec!["lifecycle"]);
        assert_eq!(
            ov.features_for_image("host"),
            vec!["param_services", "rosout", "lifecycle", "sim_time"]
        );
        let lm = LoadedModel {
            overlay: ov,
            ..LoadedModel::default()
        };
        assert_eq!(
            lm.clone().for_image(Some("mcu")).features(),
            vec!["lifecycle"]
        );
        assert_eq!(
            lm.features(),
            vec!["param_services", "rosout", "lifecycle", "sim_time"]
        );
    }

    /// (d) image > image_defaults > system.
    #[test]
    fn the_most_specific_node_interface_switch_wins() {
        let ov = o("[system]\nname = \"t\"\nnode_interfaces = \"stock\"\n\
                    [image_defaults]\nnode_interfaces = \"none\"\n\
                    [image.a]\nboard = \"x\"\n\
                    [image.b]\nboard = \"x\"\nnode_interfaces = \"stock\"\n");
        assert_eq!(
            ov.system_features(),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert!(
            ov.features_for_image("a").is_empty(),
            "defaults over system"
        );
        assert_eq!(
            ov.features_for_image("b"),
            vec!["param_services", "rosout", "sim_time"],
            "image over defaults"
        );
    }

    /// Issue #6102 -- the list form, per table, survives the overlay's
    /// render/parse round trip, and an unknown axis is refused naming the
    /// table.
    #[test]
    fn a_node_interface_list_reaches_the_image_and_round_trips() {
        let ov = o("[system]\nname = \"t\"\nnode_interfaces = [\"rosout\"]\n\
                    [image.a]\nboard = \"x\"\n\
                    [image.b]\nboard = \"x\"\nnode_interfaces = [\"param_services\", \"sim_time\"]\n\
                    [image.c]\nboard = \"x\"\nfeatures = [\"param_services\", \"lifecycle\"]\n");
        assert_eq!(ov.system_features(), vec!["rosout"]);
        assert_eq!(ov.features_for_image("a"), vec!["rosout"]);
        assert_eq!(
            ov.features_for_image("b"),
            vec!["param_services", "sim_time"]
        );
        assert_eq!(ov.features_for_image("c"), vec!["lifecycle", "rosout"]);
        let text = ov.render();
        assert!(text.contains("node_interfaces = [\"rosout\"]\n"), "{text}");
        let back = Overlay::parse(&text, Path::new("overlay.toml")).unwrap();
        assert_eq!(back, ov);
        let e = Overlay::from_system_toml_str(
            "[image.a]\nboard = \"x\"\nnode_interfaces = [\"parameters\"]\n",
            Path::new("system.toml"),
        )
        .unwrap_err();
        assert!(
            e.contains("[image.a]") && e.contains("\"param_services\""),
            "{e}"
        );
    }

    #[test]
    fn an_unknown_node_interface_word_is_refused_naming_the_table() {
        let e = Overlay::from_system_toml_str(
            "[image.a]\nboard = \"x\"\nnode_interfaces = \"some\"\n",
            Path::new("system.toml"),
        )
        .unwrap_err();
        assert!(
            e.contains("[image.a]") && e.contains("\"stock\", \"none\""),
            "{e}"
        );
    }

    /// phase-486 W8 — the retired tables are refused by name, never folded in
    /// or ignored: `[param_services]` used to be sugar for the feature.
    #[test]
    fn retired_tables_are_refused_naming_the_replacement() {
        let p = Path::new("s.toml");
        let e = Overlay::from_system_toml_str("[system]\nname = \"t\"\n[param_services]\n", p)
            .unwrap_err();
        assert!(e.contains("features = [\"param_services\"]"), "{e}");
        let e = Overlay::from_system_toml_str("[deploy.native]\nkind = \"self\"\n", p).unwrap_err();
        assert!(
            e.contains("[image.<id>]") && e.contains("[host.<name>]"),
            "{e}"
        );
    }

    #[test]
    fn lifecycle_autostart_is_read_and_an_unknown_level_is_dropped() {
        assert_eq!(
            o("[lifecycle]\nautostart = \"active\"\n")
                .lifecycle_autostart
                .as_deref(),
            Some("active")
        );
        assert_eq!(
            o("[lifecycle]\nautostart = \"bogus\"\n").lifecycle_autostart,
            None
        );
    }

    #[test]
    fn render_then_parse_round_trips() {
        let ov = o(
            "[system]\nfeatures = [\"lifecycle\", \"param_services\"]\n[lifecycle]\nautostart = \"configure\"\n",
        );
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert_eq!(back, ov);
    }

    /// Issue 2076 -- a `[[bridge]]` reaches the overlay (name, forwarded topics,
    /// direction) and survives a round trip; a bridge-only bringup is not empty.
    #[test]
    fn a_bridge_reaches_the_overlay() {
        let ov = o("[[domain]]\nname = \"a\"\nrmw = \"cyclonedds\"\nid = 0\n\
                    [[bridge]]\nname = \"gw\"\nfrom = \"zenoh:zen\"\nto = \"xrce:agent\"\n\
                    [[bridge]]\nname = \"two\"\nfrom = \"a\"\nto = \"zenoh:z\"\n\
                    topics = [\"/x\"]\nbidirectional = true\n");
        assert!(!ov.is_empty());
        assert_eq!(
            ov.bridges,
            vec![
                OverlayBridge {
                    name: "gw".into(),
                    topics: vec![],
                    bidirectional: false,
                    rmws: vec!["zenoh".into(), "xrce".into()],
                },
                OverlayBridge {
                    name: "two".into(),
                    topics: vec!["/x".into()],
                    bidirectional: true,
                    rmws: vec!["cyclonedds".into(), "zenoh".into()],
                },
            ]
        );
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert_eq!(back, ov);
    }

    /// Issue 2019 -- `[[component]] stack_bytes` reaches the overlay keyed by
    /// the component's name, survives a round trip, and a bad value or a
    /// nameless row is refused naming the file.
    #[test]
    fn a_component_stack_reaches_the_overlay() {
        let ov = o(
            "[[component]]\npkg = \"p\"\nclass = \"p::A\"\nname = \"urgent\"\n\
                    stack_bytes = 6144\n\
                    [[component]]\npkg = \"q\"\nclass = \"q::B\"\nname = \"lazy\"\n",
        );
        assert_eq!(
            ov.component_stacks,
            BTreeMap::from([("urgent".to_string(), 6144)])
        );
        assert!(!ov.is_empty(), "a stated stack is an overlay fact");
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert_eq!(back, ov);
        let p = Path::new("system.toml");
        assert!(
            Overlay::from_system_toml_str("[[component]]\nname = \"a\"\nstack_bytes = 0\n", p)
                .unwrap_err()
                .contains("positive")
        );
        assert!(
            Overlay::from_system_toml_str("[[component]]\nstack_bytes = 4096\n", p)
                .unwrap_err()
                .contains("name")
        );
    }

    #[test]
    fn parse_refuses_a_newer_version_and_unknown_tables() {
        let p = Path::new("nros.toml");
        assert!(
            Overlay::parse("[meta]\nversion = 99\n", p)
                .unwrap_err()
                .contains("newer")
        );
        assert!(
            Overlay::parse("[meta]\nversion = 1\n[deploy]\n", p)
                .unwrap_err()
                .contains("unknown")
        );
    }

    #[test]
    fn an_image_adds_switches_over_the_system_list_and_defaults_apply_to_every_image() {
        let ov = o("[system]\nfeatures = [\"safety\"]\n\
                    [image_defaults]\nfeatures = [\"rosout\"]\n\
                    [image.a]\nboard = \"linux\"\nfeatures = [\"param_services\"]\n\
                    [image.b]\nboard = \"linux\"\n");
        assert_eq!(
            ov.features_for_image("a"),
            vec!["safety", "rosout", "param_services", "sim_time"]
        );
        assert_eq!(
            ov.features_for_image("b"),
            vec!["safety", "rosout", "param_services", "sim_time"]
        );
        // An image the overlay does not mention builds with the system list,
        // plus the stock set every image gets by default.
        assert_eq!(
            ov.features_for_image("c"),
            vec!["safety", "param_services", "rosout", "sim_time"]
        );
        let back = Overlay::parse(&ov.render(), Path::new("nros.toml")).unwrap();
        assert_eq!(back, ov);
    }

    #[test]
    fn a_switch_only_one_image_states_stays_off_the_others() {
        let ov = o("[image.linux]\nfeatures = [\"lifecycle\"]\n[image.mcu]\nboard = \"x\"\n");
        assert!(ov.features.is_empty());
        assert_eq!(
            ov.features_for_image("linux"),
            vec!["lifecycle", "param_services", "rosout", "sim_time"]
        );
        assert_eq!(
            ov.features_for_image("mcu"),
            vec!["param_services", "rosout", "sim_time"]
        );
    }

    #[test]
    fn an_unknown_image_switch_is_refused_naming_the_image() {
        let e = Overlay::from_system_toml_str(
            "[image.linux]\nfeatures = [\"param_servics\"]\n",
            Path::new("system.toml"),
        )
        .unwrap_err();
        assert!(
            e.contains("[image.linux]") && e.contains("param_servics"),
            "{e}"
        );
    }

    #[test]
    fn write_beside_writes_and_a_switch_removed_deletes_the_file() {
        let dir = std::env::temp_dir().join(format!("nros-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = dir.join("system.toml");
        let model = dir.join("system_model.yaml");
        std::fs::write(&st, "[system]\nfeatures = [\"param_services\"]\n").unwrap();
        let written = write_beside(&model, &st).unwrap().expect("written");
        assert_eq!(written, dir.join(OVERLAY_FILE));
        let mtime = std::fs::metadata(&written).unwrap().modified().unwrap();
        // Same content: the file is not rewritten.
        write_beside(&model, &st).unwrap();
        assert_eq!(
            std::fs::metadata(&written).unwrap().modified().unwrap(),
            mtime
        );
        // Switch removed: the stale file goes.
        std::fs::write(&st, "[system]\nname = \"t\"\n").unwrap();
        assert_eq!(write_beside(&model, &st).unwrap(), None);
        assert!(!written.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---- phase-486 W3: the reader side ----

    use ros_launch_manifest_model::{Autostart, Deploy, NodeInstance, SystemModel};

    fn nodes(vals: &[(&str, Option<Autostart>)]) -> SystemModel {
        let mut m = SystemModel::default();
        for (fqn, a) in vals {
            m.structure.nodes.insert(
                (*fqn).to_string(),
                NodeInstance {
                    lifecycle_autostart: *a,
                    ..NodeInstance::default()
                },
            );
        }
        m
    }

    #[test]
    fn nodes_that_agree_win_over_the_overlay_default() {
        let m = nodes(&[
            ("/a", Some(Autostart::Active)),
            ("/b", None),
            ("/c", Some(Autostart::Active)),
        ]);
        let o = Overlay {
            lifecycle_autostart: Some("configure".into()),
            ..Overlay::default()
        };
        assert_eq!(
            reduce_lifecycle_autostart(&m, &o).unwrap(),
            Some(Autostart::Active)
        );
    }

    #[test]
    fn no_node_stating_one_takes_the_overlay_default() {
        let m = nodes(&[("/a", None)]);
        let o = Overlay {
            lifecycle_autostart: Some("configure".into()),
            ..Overlay::default()
        };
        assert_eq!(
            reduce_lifecycle_autostart(&m, &o).unwrap(),
            Some(Autostart::Configure)
        );
        assert_eq!(
            reduce_lifecycle_autostart(&m, &Overlay::default()).unwrap(),
            None
        );
    }

    /// The first-node-wins readers this replaces would have answered `None`
    /// here (BTreeMap order puts `/a` first) and silently booted `/b` wrong.
    #[test]
    fn two_nodes_that_disagree_are_refused_by_name() {
        let m = nodes(&[
            ("/a", Some(Autostart::None)),
            ("/b", Some(Autostart::Active)),
        ]);
        let e = reduce_lifecycle_autostart(&m, &Overlay::default()).unwrap_err();
        assert!(e.contains("/a") && e.contains("/b"), "{e}");
    }

    // ---- RFC-0128 D2/D6 (phase-554 W2): the managed nodes ----

    fn managed(vals: &[(&str, bool, Option<Autostart>)]) -> SystemModel {
        let mut m = SystemModel::default();
        for (fqn, lc, a) in vals {
            m.structure.nodes.insert(
                (*fqn).to_string(),
                NodeInstance {
                    lifecycle: *lc,
                    lifecycle_autostart: *a,
                    ..NodeInstance::default()
                },
            );
        }
        m
    }

    fn rows(v: &[ManagedNode]) -> Vec<(&str, &str, Option<Autostart>)> {
        v.iter()
            .map(|n| (n.namespace.as_str(), n.name.as_str(), n.autostart))
            .collect()
    }

    #[test]
    fn each_managed_node_takes_its_own_autostart_in_launch_order() {
        // Declaration order, not FQN order: `/z` before `/a`.
        let m = managed(&[
            ("/z/talker", true, Some(Autostart::Active)),
            ("/a", true, Some(Autostart::None)),
        ]);
        let got = managed_nodes(&m, &Overlay::default());
        assert_eq!(
            rows(&got),
            [
                ("/z", "talker", Some(Autostart::Active)),
                ("/", "a", Some(Autostart::None)),
            ]
        );
        assert_eq!(got[0].fqn, "/z/talker");
        assert_eq!(
            got.iter()
                .map(ManagedNode::autostart_code)
                .collect::<Vec<_>>(),
            [2, 0]
        );
    }

    #[test]
    fn the_overlay_default_fills_only_nodes_that_state_none() {
        let m = managed(&[("/a", true, None), ("/b", true, Some(Autostart::None))]);
        let o = Overlay {
            lifecycle_autostart: Some("configure".into()),
            ..Overlay::default()
        };
        assert_eq!(
            rows(&managed_nodes(&m, &o)),
            [
                ("/", "a", Some(Autostart::Configure)),
                ("/", "b", Some(Autostart::None)),
            ]
        );
        // No default either: unset, which the runtime reads as `none`.
        let got = managed_nodes(&m, &Overlay::default());
        assert_eq!(got[0].autostart, None);
        assert_eq!(got[0].autostart_code(), 0);
    }

    #[test]
    fn an_unmanaged_node_is_not_listed_even_with_a_default() {
        let m = managed(&[("/plain", false, None), ("/managed", true, None)]);
        let o = Overlay {
            lifecycle_autostart: Some("active".into()),
            ..Overlay::default()
        };
        assert_eq!(
            rows(&managed_nodes(&m, &o)),
            [("/", "managed", Some(Autostart::Active))]
        );
        // An image with no managed node gets no machine, whatever the default.
        let none = managed(&[("/plain", false, None)]);
        assert!(managed_nodes(&none, &o).is_empty());
    }

    #[test]
    fn a_managed_node_placed_elsewhere_is_not_listed() {
        let mut m = managed(&[("/here", true, None), ("/there", true, None)]);
        m.execution.deploy.insert("/here".into(), Deploy::default());
        assert_eq!(
            rows(&managed_nodes(&m, &Overlay::default())),
            [("/", "here", None)]
        );
    }

    /// The one-value rule refused this; per-node machines boot it as stated.
    #[test]
    fn two_managed_nodes_that_disagree_are_not_an_error() {
        let m = managed(&[
            ("/a", true, Some(Autostart::None)),
            ("/b", true, Some(Autostart::Active)),
        ]);
        assert_eq!(
            rows(&managed_nodes(&m, &Overlay::default())),
            [
                ("/", "a", Some(Autostart::None)),
                ("/", "b", Some(Autostart::Active))
            ]
        );
    }

    #[test]
    fn split_fqn_names_the_root_namespace_slash() {
        assert_eq!(split_fqn("/talker"), ("/".into(), "talker".into()));
        assert_eq!(split_fqn("/a/b/talker"), ("/a/b".into(), "talker".into()));
        assert_eq!(split_fqn("talker"), ("/".into(), "talker".into()));
    }

    #[test]
    fn placement_is_membership_of_a_non_empty_map() {
        let mut m = nodes(&[("/a", None), ("/b", None)]);
        assert!(
            placed_here(&m, "/a") && placed_here(&m, "/b"),
            "an empty map places everything"
        );
        m.execution.deploy.insert("/a".into(), Deploy::default());
        assert!(placed_here(&m, "/a"));
        assert!(
            !placed_here(&m, "/b"),
            "absent from a non-empty map = placed elsewhere"
        );
    }

    #[test]
    fn a_model_carrying_switches_with_no_overlay_is_refused() {
        let dir = std::env::temp_dir().join(format!("nros-overlay-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system_model.yaml");
        // The shape an rlm before `v0.1.55` wrote: switches in the model.
        std::fs::write(
            &path,
            "meta:\n  version: 2\nstructure: {}\nexecution:\n  features:\n  - param_services\n",
        )
        .unwrap();
        let e = load_beside(&path).unwrap_err();
        assert!(
            e.contains("nros configure") && e.contains("param_services"),
            "{e}"
        );
        // No switches in the model and no file: nothing stated, no error.
        std::fs::write(&path, "meta:\n  version: 2\nstructure: {}\n").unwrap();
        assert_eq!(load_beside(&path).unwrap(), Overlay::default());
        // With the file, the file answers, whatever the model carries.
        std::fs::write(
            &path,
            "meta:\n  version: 2\nstructure: {}\nexecution:\n  features:\n  - param_services\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(OVERLAY_FILE),
            "[meta]\nversion = 1\n[system]\nfeatures = [\"safety\"]\n",
        )
        .unwrap();
        assert_eq!(load_beside(&path).unwrap().features, vec!["safety"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_legacy_projection_moves_switches_out_of_the_model() {
        let l = LoadedModel::from_legacy_yaml(
            "meta:\n  version: 2\nstructure: {}\nexecution:\n  features:\n  - param_services\n",
        )
        .unwrap();
        assert_eq!(l.features(), vec!["param_services", "rosout", "sim_time"]);
        assert!(legacy_projected_features("meta:\n  version: 2\nstructure: {}\n").is_empty());
        assert!(legacy_projected_features("not: [a model").is_empty());
    }
}
