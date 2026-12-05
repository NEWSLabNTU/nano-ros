//! Which node interfaces an image gets.
//!
//! An upstream rclcpp node serves the six parameter services, publishes
//! `/rosout` and declares `use_sim_time` without its author asking. nano-ros
//! builds those as capability axes (`param_services`, `rosout`, `sim_time`) a
//! bringup DECLARES in `features`. This
//! module is the ONE place that turns the declared list into the list an image
//! is built with: every reader of a bringup's or a leaf's `features` (the
//! overlay beside a model, the leaf reader, the CLI's strict `SystemToml`, and
//! everything downstream of them -- the sizing descriptor's `infra_families`,
//! the Zephyr Kconfig symbols, `NROS_FEATURES`) goes through
//! [`effective_features`], so changing the default is one constant here
//! ([`DEFAULT_NODE_INTERFACES`]). `check-node-interface-readers` refuses a
//! read of the declared key that bypasses it.
//!
//! The per-image switch is `node_interfaces = "stock" | "none"`, stated in
//! `[system]`, `[image_defaults]` or `[image.<id>]`; the most specific one
//! wins ([`resolve`]). It has no environment carrier: it travels only as the
//! effective feature list the carriers above already hold.

use serde::{Deserialize, Serialize};

/// The stock node interfaces, as capability axes: the six parameter services,
/// the `/rosout` publisher and the `use_sim_time` parameter (with the `/clock`
/// subscription it switches on) an rclcpp node has by default.
pub const STOCK: &[&str] = &["param_services", "rosout", "sim_time"];

/// The `system.toml` key the switch is written under.
pub const KEY: &str = "node_interfaces";

/// The per-image switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeInterfaces {
    /// The stock set is added to whatever the image declares.
    Stock,
    /// The stock set is removed, even where a broader table declared it.
    None,
    /// The stock set without `/rosout`: what an image that would get the
    /// stock set resolves to when it logs in the compact format, which has no
    /// finished text for `/rosout` to publish ([`compact_log_default`]).
    /// Never written by a user: `system.toml` refuses the spelling, and only
    /// the overlay `nros configure` writes carries it.
    // RFC-0145 D8 (user ruling 2026-12-01).
    #[serde(skip_deserializing, rename = "stock-without-rosout")]
    StockWithoutRosout,
}

/// The `/rosout` axis, the one stock axis a compact-format image cannot serve.
pub const ROSOUT: &str = "rosout";

/// The registry knob that picks the log line format (`text` or `compact`),
/// flattened the way `[image.<id>.knobs.<group>]` is read.
pub const LOG_FORMAT_KNOB: &str = "log.format";

/// Whether an image's own knob table (`[image.<id>.knobs]` over
/// `[image_defaults.knobs]`, already flattened) states the compact log
/// format. A format stated any other way (the environment, a board's
/// `[knobs]`) does not reach the feature list, so `/rosout` stays and
/// `nros-log` refuses the pair by name.
pub fn states_compact_log(
    knobs: &std::collections::BTreeMap<String, crate::leaf_system::KnobValue>,
) -> bool {
    matches!(
        knobs.get(LOG_FORMAT_KNOB),
        Some(crate::leaf_system::KnobValue::Str(s)) if s == "compact"
    )
}

/// The switch a compact-format image resolves to: an image that would get the
/// stock set (`resolved`, already through [`resolve`]; `None` = the default)
/// gets it without `/rosout`, so it builds instead of meeting `nros-log`'s
/// refusal. An image that declares `rosout` itself keeps its switch and is
/// still refused: the drop applies to the stock set only, never to a
/// statement. Anything else is returned unchanged.
pub fn compact_log_default<S: AsRef<str>>(
    resolved: Option<NodeInterfaces>,
    declared: &[S],
    compact: bool,
) -> Option<NodeInterfaces> {
    let stock = resolved.or(DEFAULT_NODE_INTERFACES) == Some(NodeInterfaces::Stock);
    if compact && stock && !declared.iter().any(|f| f.as_ref() == ROSOUT) {
        Some(NodeInterfaces::StockWithoutRosout)
    } else {
        resolved
    }
}

/// The note a build prints for an image [`compact_log_default`] took `/rosout`
/// from, so the missing topic is never a surprise.
pub fn compact_log_note(image: &str) -> String {
    format!(
        "note: image `{image}` logs in the compact format, so it does not publish /rosout \
         (its log lines are decoded on the host instead); the other stock node interfaces \
         are kept"
    )
}

/// What an image that states no switch gets: the stock set, as on stock ROS 2.
///
/// Every image on every board serves the six parameter services and
/// publishes `/rosout` unless it opts out with `node_interfaces = "none"`.
/// `None` here would mean "as declared": no stock interface added or removed.
pub const DEFAULT_NODE_INTERFACES: Option<NodeInterfaces> = Some(NodeInterfaces::Stock);

impl NodeInterfaces {
    /// The spelling in `system.toml` and in the overlay.
    pub fn as_str(self) -> &'static str {
        match self {
            NodeInterfaces::Stock => "stock",
            NodeInterfaces::None => "none",
            NodeInterfaces::StockWithoutRosout => "stock-without-rosout",
        }
    }

    /// Parse the spelling; anything else is an error naming both.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "stock" => Ok(NodeInterfaces::Stock),
            "none" => Ok(NodeInterfaces::None),
            other => Err(format!(
                "`{KEY} = \"{other}\"` is not one of \"stock\", \"none\""
            )),
        }
    }
}

/// THE function: the capability axes an image is built with, from what it
/// declares and the switch that applies to it (already resolved by
/// [`resolve`]; `None` = the image states no switch, so
/// [`DEFAULT_NODE_INTERFACES`] applies).
///
/// `Stock` appends each stock axis the declaration lacks; `None` removes every
/// stock axis, declared or not, so an image can opt out of a set a broader
/// table (`[system]`) declared for every image. Order is preserved, the first
/// spelling kept.
pub fn effective_features<S: AsRef<str>>(
    declared: &[S],
    switch: Option<NodeInterfaces>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in declared {
        let f = f.as_ref();
        if !out.iter().any(|o| o == f) {
            out.push(f.to_string());
        }
    }
    match switch.or(DEFAULT_NODE_INTERFACES) {
        None => {}
        Some(NodeInterfaces::Stock) => {
            for s in STOCK {
                if !out.iter().any(|o| o == s) {
                    out.push((*s).to_string());
                }
            }
        }
        Some(NodeInterfaces::None) => out.retain(|f| !STOCK.contains(&f.as_str())),
        // Adds the rest of the stock set and removes nothing: a declared
        // `rosout` stays, for `nros-log` to refuse by name.
        Some(NodeInterfaces::StockWithoutRosout) => {
            for s in STOCK.iter().filter(|s| **s != ROSOUT) {
                if !out.iter().any(|o| o == s) {
                    out.push((*s).to_string());
                }
            }
        }
    }
    out
}

/// THE composition of ONE IMAGE's capability axes: the system's declared list,
/// then what the image adds over it (`[image_defaults] features` followed by
/// `[image.<id>] features`, folded by the caller), through the switch that
/// applies to that image (already [`resolve`]d, most specific table first).
///
/// Every road that builds or sizes an image composes its list here -- the
/// overlay beside a model (`Overlay::features_for_image`), the leaf reader
/// (`LeafSystem::features`) and the CLI's strict `SystemToml`
/// (`SystemToml::with_image_features`) -- so a per-image statement reaches the
/// build and the pools together, or neither.
// Issue 2700: the generated workspace entry built and sized from the system
// list alone, so an image's own `features` and `node_interfaces` were ignored.
pub fn image_features<S: AsRef<str>, T: AsRef<str>>(
    system: &[S],
    image: &[T],
    switch: Option<NodeInterfaces>,
) -> Vec<String> {
    let declared: Vec<&str> = system
        .iter()
        .map(AsRef::as_ref)
        .chain(image.iter().map(AsRef::as_ref))
        .collect();
    effective_features(&declared, switch)
}

/// The switch an image's ENTRY implies when no table states one: `None` for
/// an entry framework that registers none of the runtime's node services
/// ([`crate::FRAMEWORKS_WITHOUT_NODE_SERVICES`]), so the stock set is not added
/// to an image that cannot serve it. Otherwise no switch, and
/// [`DEFAULT_NODE_INTERFACES`] applies.
///
/// `declared` is the image's declared list (system plus image). If it names a
/// stock axis itself, the entry implies nothing: `None` would remove that
/// declaration in silence, where the default keeps it for `nros::main!` to
/// refuse by name. `framework` is the image's STATED `framework` (over
/// `[image_defaults]`); an image that states none boots its board's first
/// framework, and every board's first one serves them.
// Issue 2772: derived from the entry's capability, so a new RTIC image needs
// no hand-written opt-out to build.
pub fn entry_default<S: AsRef<str>>(
    framework: Option<&str>,
    declared: &[S],
) -> Option<NodeInterfaces> {
    let declares_stock = declared.iter().any(|f| STOCK.contains(&f.as_ref()));
    framework
        .and_then(crate::framework_without_node_services)
        .filter(|_| !declares_stock)
        .map(|_| NodeInterfaces::None)
}

/// The switch that applies: the most specific table that states one --
/// `[image.<id>]`, then `[image_defaults]`, then `[system]` -- and, when none
/// does, what the image's entry implies (`entry`, from [`entry_default`]).
pub fn resolve(
    image: Option<NodeInterfaces>,
    image_defaults: Option<NodeInterfaces>,
    system: Option<NodeInterfaces>,
    entry: Option<NodeInterfaces>,
) -> Option<NodeInterfaces> {
    image.or(image_defaults).or(system).or(entry)
}

/// [`from_table`] for the overlay `nros configure` writes, which may also carry the
/// resolved-only [`NodeInterfaces::StockWithoutRosout`].
pub fn from_overlay_table(
    t: Option<&toml::Value>,
    what: &str,
) -> Result<Option<NodeInterfaces>, String> {
    match t.and_then(|t| t.get(KEY)).and_then(|v| v.as_str()) {
        Some(s) if s == NodeInterfaces::StockWithoutRosout.as_str() => {
            Ok(Some(NodeInterfaces::StockWithoutRosout))
        }
        _ => from_table(t, what),
    }
}

/// Read the switch from one parsed `system.toml` table (`[system]`,
/// `[image_defaults]` or `[image.<id>]`). `what` names the table in the
/// error. Absent table or key = `None`.
pub fn from_table(t: Option<&toml::Value>, what: &str) -> Result<Option<NodeInterfaces>, String> {
    let Some(v) = t.and_then(|t| t.get(KEY)) else {
        return Ok(None);
    };
    let s = v
        .as_str()
        .ok_or_else(|| format!("`{what} {KEY}` must be a string, \"stock\" or \"none\""))?;
    NodeInterfaces::parse(s)
        .map(Some)
        .map_err(|e| format!("`{what}`: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_stating_no_switch_gets_the_stock_set() {
        assert_eq!(DEFAULT_NODE_INTERFACES, Some(NodeInterfaces::Stock));
        let none: [&str; 0] = [];
        assert_eq!(
            effective_features(&none, None),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert_eq!(
            effective_features(&["lifecycle", "param_services"], None),
            vec!["lifecycle", "param_services", "rosout", "sim_time"]
        );
    }

    #[test]
    fn an_image_stating_none_gets_only_what_it_declares_beyond_the_stock_set() {
        let none: [&str; 0] = [];
        assert!(effective_features(&none, Some(NodeInterfaces::None)).is_empty());
        assert_eq!(
            effective_features(&["lifecycle"], Some(NodeInterfaces::None)),
            vec!["lifecycle"]
        );
    }

    #[test]
    fn stock_adds_the_stock_set_once() {
        let none: [&str; 0] = [];
        assert_eq!(
            effective_features(&none, Some(NodeInterfaces::Stock)),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert_eq!(
            effective_features(&["rosout", "lifecycle"], Some(NodeInterfaces::Stock)),
            vec!["rosout", "lifecycle", "param_services", "sim_time"]
        );
    }

    #[test]
    fn none_removes_the_stock_set_and_keeps_the_rest() {
        assert_eq!(
            effective_features(
                &[
                    "param_services",
                    "lifecycle",
                    "rosout",
                    "sim_time",
                    "safety"
                ],
                Some(NodeInterfaces::None)
            ),
            vec!["lifecycle", "safety"]
        );
    }

    #[test]
    fn an_image_adds_over_the_system_and_its_switch_applies_to_the_union() {
        let none: [&str; 0] = [];
        // An image-level opt-in joins the system list, once; no switch is
        // the stock set (phase-556 W13).
        assert_eq!(
            image_features(&["lifecycle"], &["safety", "lifecycle"], None),
            vec![
                "lifecycle",
                "safety",
                "param_services",
                "rosout",
                "sim_time"
            ]
        );
        // An image-level opt-out removes a stock axis the SYSTEM declared.
        assert_eq!(
            image_features(
                &["param_services", "rosout", "lifecycle"],
                &none,
                Some(NodeInterfaces::None)
            ),
            vec!["lifecycle"]
        );
        // And a stock axis the image itself declared.
        assert!(image_features(&none, &["rosout"], Some(NodeInterfaces::None)).is_empty());
        // No image statement is the system list through the system switch.
        assert_eq!(
            image_features(&["lifecycle"], &none, Some(NodeInterfaces::Stock)),
            effective_features(&["lifecycle"], Some(NodeInterfaces::Stock))
        );
    }

    #[test]
    fn the_most_specific_table_wins() {
        use NodeInterfaces::{None as Off, Stock};
        assert_eq!(
            resolve(Some(Off), Some(Stock), Some(Stock), None),
            Some(Off)
        );
        assert_eq!(resolve(None, Some(Off), Some(Stock), None), Some(Off));
        assert_eq!(resolve(None, None, Some(Stock), None), Some(Stock));
        assert_eq!(resolve(None, None, None, None), None);
    }

    #[test]
    fn the_key_refuses_an_unknown_word_and_a_non_string() {
        let t: toml::Value = toml::from_str("node_interfaces = \"all\"").unwrap();
        let e = from_table(Some(&t), "[system]").unwrap_err();
        assert!(e.contains("\"stock\", \"none\""), "{e}");
        let t: toml::Value = toml::from_str("node_interfaces = true").unwrap();
        assert!(from_table(Some(&t), "[system]").is_err());
        let t: toml::Value = toml::from_str("node_interfaces = \"stock\"").unwrap();
        assert_eq!(
            from_table(Some(&t), "[system]").unwrap(),
            Some(NodeInterfaces::Stock)
        );
        assert_eq!(from_table(None, "[system]").unwrap(), None);
    }

    /// Issue 2772 -- an entry that registers none of the runtime's node
    /// services gets no stock set by default, so an RTIC image builds without a
    /// hand-written opt-out; any table that states a switch still wins, and a
    /// stated `stock` reaches `nros::main!`'s refusal.
    #[test]
    fn an_entry_without_node_services_defaults_to_none() {
        use NodeInterfaces::{None as Off, Stock};
        let none: [&str; 0] = [];
        assert_eq!(entry_default(Some("rtic"), &none), Some(Off));
        assert_eq!(entry_default(Some("rtic"), &["lifecycle"]), Some(Off));
        // A stated stock axis is kept for the macro to refuse by name.
        assert_eq!(entry_default(Some("rtic"), &["param_services"]), None);
        assert_eq!(entry_default(Some("owned-spin"), &none), None);
        assert_eq!(entry_default(None, &none), None);
        for name in crate::FRAMEWORKS {
            let lacks = crate::framework_without_node_services(name).is_some();
            assert_eq!(entry_default(Some(name), &none).is_some(), lacks, "{name}");
        }
        for (name, _) in crate::FRAMEWORKS_WITHOUT_NODE_SERVICES {
            assert!(
                crate::FRAMEWORKS.contains(name),
                "{name} is not a framework"
            );
        }
        let rtic = entry_default(Some("rtic"), &none);
        assert_eq!(resolve(None, None, None, rtic), Some(Off));
        assert_eq!(resolve(None, None, Some(Stock), rtic), Some(Stock));
        assert_eq!(resolve(Some(Stock), None, None, rtic), Some(Stock));
        assert!(effective_features(&none, resolve(None, None, None, rtic)).is_empty());
    }

    #[test]
    fn a_compact_image_drops_only_the_stock_rosout() {
        use NodeInterfaces::{Stock, StockWithoutRosout};
        let none: [&str; 0] = [];
        assert_eq!(
            compact_log_default(Option::None, &none, true),
            Some(StockWithoutRosout)
        );
        assert_eq!(
            compact_log_default(Some(Stock), &none, true),
            Some(StockWithoutRosout)
        );
        assert_eq!(
            effective_features(&none, Some(StockWithoutRosout)),
            vec!["param_services", "sim_time"]
        );
        // A statement is never dropped: `nros-log` refuses it by name.
        assert_eq!(
            compact_log_default(Option::None, &["rosout"], true),
            Option::None
        );
        assert_eq!(
            effective_features(&["rosout"], Some(StockWithoutRosout)),
            vec!["rosout", "param_services", "sim_time"]
        );
        // `none`, and a text image, are untouched.
        assert_eq!(
            compact_log_default(Some(NodeInterfaces::None), &none, true),
            Some(NodeInterfaces::None)
        );
        assert_eq!(
            compact_log_default(Option::None, &none, false),
            Option::None
        );
    }

    #[test]
    fn the_resolved_only_spelling_is_refused_from_a_user() {
        let t: toml::Value = toml::from_str("node_interfaces = \"stock-without-rosout\"").unwrap();
        assert!(from_table(Some(&t), "[image.a]").is_err());
        assert!(toml::from_str::<NodeInterfaces>("\"stock-without-rosout\"").is_err());
        assert_eq!(
            from_overlay_table(Some(&t), "[image.a]").unwrap(),
            Some(NodeInterfaces::StockWithoutRosout)
        );
    }

    #[test]
    fn the_compact_format_is_read_from_the_log_format_knob() {
        use crate::leaf_system::KnobValue;
        let mut k = std::collections::BTreeMap::new();
        assert!(!states_compact_log(&k));
        k.insert(LOG_FORMAT_KNOB.to_string(), KnobValue::Str("text".into()));
        assert!(!states_compact_log(&k));
        k.insert(
            LOG_FORMAT_KNOB.to_string(),
            KnobValue::Str("compact".into()),
        );
        assert!(states_compact_log(&k));
    }
}
