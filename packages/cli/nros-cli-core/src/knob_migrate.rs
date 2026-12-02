//! `nros configure --migrate`'s rewrite of RETIRED knob spellings in a
//! `system.toml` (`[image.<id>.knobs.zephyr] heap_size` →
//! `[image.<id>.knobs.memory] heap_bytes`).
//!
//! The spellings, their replacements and their unit factors are the compiled
//! knob registry's, read through [`nros_zephyr_build::toml_retirement`]: the
//! same answer the configure's refusal
//! ([`nros_zephyr_build::retired_toml_refusal`]) words. There is no second
//! list here, so the migration rewrites exactly what a configure refuses
//! with "is retired: write ... instead", and a spelling a person must replace
//! by hand (a retired knob, a manual retirement) is reported with the
//! refusal's own sentence and left in place.
//!
//! The edit is `toml_edit`'s, so comments and layout survive: a renamed key
//! keeps its comments and its place in its table, and a table every key of
//! which moved to a group that did not exist is renamed where it stands.

use eyre::{Result, eyre};
use nros_zephyr_build::TomlRetirement;
use toml_edit::{DocumentMut, ImDocument, Item, Key, Table, Value};

use crate::rlm_migrate::AppliedEdit;

/// The rewrite id `--migrate` prints for a renamed knob.
pub const REWRITE: &str = "retired-knob";

/// One retired spelling found in a `[knobs]` table.
struct Found {
    /// Path of the `[knobs]` table: `["image", "zephyr", "knobs"]`.
    knobs: Vec<String>,
    /// Group path under it: `["zephyr"]`, `["zenoh", "wire"]`.
    group: Vec<String>,
    name: String,
    line: usize,
}

impl Found {
    fn key(&self) -> String {
        let mut k = self.group.join(".");
        if !k.is_empty() {
            k.push('.');
        }
        k.push_str(&self.name);
        k
    }

    fn table(&self) -> String {
        self.knobs.join(".")
    }
}

/// Rewrite every retired knob spelling in a `system.toml`'s
/// `[image.<id>.knobs]` and `[image_defaults.knobs]` tables. Returns the
/// text, one edit per moved key, and a sentence per spelling left for a hand
/// edit. Text with nothing retired comes back byte-identical.
///
/// # Errors
///
/// `src` is not TOML.
pub fn migrate_knob_spellings(src: &str) -> Result<(String, Vec<AppliedEdit>, Vec<String>)> {
    let im = ImDocument::parse(src.to_string()).map_err(|e| eyre!("{e}"))?;
    let mut found = Vec::new();
    for knobs in knobs_tables(im.as_table()) {
        let Some(t) = table_at(im.as_table(), &knobs) else {
            continue;
        };
        collect(src, t, &knobs, &mut Vec::new(), &mut found);
    }
    if found.is_empty() {
        return Ok((src.to_string(), Vec::new(), Vec::new()));
    }
    let mut doc: DocumentMut = src
        .parse()
        .map_err(|e: toml_edit::TomlError| eyre!("{e}"))?;
    let mut edits = Vec::new();
    let mut skipped = Vec::new();
    for f in &found {
        let key = f.key();
        let table = f.table();
        match nros_zephyr_build::toml_retirement(&key) {
            None => {}
            Some(TomlRetirement::Manual { .. }) => {
                skipped.push(
                    nros_zephyr_build::retired_toml_refusal(&table, &key)
                        .unwrap_or_else(|| format!("`[{table}] {key}` is retired")),
                );
            }
            Some(TomlRetirement::Renamed { row, entry }) => {
                let to: Vec<String> = row.image_key.split('.').map(str::to_string).collect();
                match move_key(doc.as_table_mut(), f, &to, i64::from(entry.factor)) {
                    Ok(()) => edits.push(AppliedEdit {
                        line: f.line,
                        rewrite: REWRITE,
                        path: format!("{table}.{key} -> {table}.{}", row.image_key),
                    }),
                    Err(why) => skipped.push(format!(
                        "`[{table}] {key}` is retired for `{}`, but {why}",
                        row.image_key
                    )),
                }
            }
        }
    }
    Ok((doc.to_string(), edits, skipped))
}

/// The `[knobs]` tables a `system.toml` states: `image_defaults.knobs` and
/// every `image.<id>.knobs`.
fn knobs_tables(root: &Table) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    if root
        .get("image_defaults")
        .and_then(|d| d.get("knobs"))
        .is_some()
    {
        out.push(vec!["image_defaults".into(), "knobs".into()]);
    }
    if let Some(images) = root.get("image").and_then(Item::as_table_like) {
        for (id, img) in images.iter() {
            if img.get("knobs").is_some() {
                out.push(vec!["image".into(), id.to_string(), "knobs".into()]);
            }
        }
    }
    out
}

fn table_at<'a>(root: &'a Table, path: &[String]) -> Option<&'a Table> {
    path.iter()
        .try_fold(root, |t, seg| t.get(seg).and_then(Item::as_table))
}

fn table_at_mut<'a>(root: &'a mut Table, path: &[String]) -> Option<&'a mut Table> {
    path.iter()
        .try_fold(root, |t, seg| t.get_mut(seg).and_then(Item::as_table_mut))
}

/// Every retired spelling under `t`. An inline table (`zephyr = { .. }`) is
/// walked too, so its retired keys are found; [`move_key`] then leaves them
/// for a hand edit, since it rewrites plain tables only.
fn collect(
    src: &str,
    t: &dyn toml_edit::TableLike,
    knobs: &[String],
    group: &mut Vec<String>,
    out: &mut Vec<Found>,
) {
    for (k, item) in t.iter() {
        if let Some(sub) = item.as_table_like() {
            group.push(k.to_string());
            collect(src, sub, knobs, group, out);
            group.pop();
            continue;
        }
        let mut key = group.join(".");
        if !key.is_empty() {
            key.push('.');
        }
        key.push_str(k);
        if nros_zephyr_build::toml_retirement(&key).is_none() {
            continue;
        }
        let line = t
            .key(k)
            .and_then(Key::span)
            .map_or(0, |s| src[..s.start].matches('\n').count() + 1);
        out.push(Found {
            knobs: knobs.to_vec(),
            group: group.clone(),
            name: k.to_string(),
            line,
        });
    }
}

/// Move `f`'s key to `to` (the registry's `<group>[.<sub>].<name>`) under the
/// same `[knobs]` table, its value times `factor`. Refuses, touching nothing,
/// when the value cannot be scaled, the new key is already set, or a table on
/// the way is not a plain table.
fn move_key(root: &mut Table, f: &Found, to: &[String], factor: i64) -> Result<(), String> {
    let (new_name, new_group) = to.split_last().ok_or("the registry names no key")?;
    let knobs = table_at_mut(root, &f.knobs).ok_or("its table is not a plain table")?;
    // Check everything before the first change.
    let src = table_at(knobs, &f.group).ok_or("its table is not a plain table")?;
    let value = src.get(&f.name).cloned().ok_or("the key went missing")?;
    let value = scaled(value, factor)?;
    let mut probe: Option<&Table> = Some(knobs);
    for seg in new_group {
        probe = match probe.and_then(|t| t.get(seg)) {
            None => None,
            Some(Item::Table(t)) => Some(t),
            Some(_) => return Err(format!("`{seg}` is not a plain table, edit it by hand")),
        };
        if probe.is_none() {
            break;
        }
    }
    if probe.is_some_and(|t| t.contains_key(new_name)) {
        return Err(format!(
            "`{}` is already set, so keep one of the two by hand",
            to.join(".")
        ));
    }

    if f.group.as_slice() == new_group {
        // Same table: rename in place, keeping the key's position.
        let t = table_at_mut(knobs, &f.group).ok_or("its table is not a plain table")?;
        let order: Vec<String> = t.iter().map(|(k, _)| k.to_string()).collect();
        let entries: Vec<(Key, Item)> = order.iter().filter_map(|k| t.remove_entry(k)).collect();
        for (k, item) in entries {
            if k.get() == f.name {
                let renamed = Key::new(new_name.as_str()).with_leaf_decor(k.leaf_decor().clone());
                t.insert_formatted(&renamed, value.clone());
            } else {
                t.insert_formatted(&k, item);
            }
        }
        return Ok(());
    }

    let src = table_at_mut(knobs, &f.group).ok_or("its table is not a plain table")?;
    let (old_key, _) = src.remove_entry(&f.name).ok_or("the key went missing")?;
    let emptied = src.is_empty() && !src.is_implicit() && !src.is_dotted();
    let (src_pos, src_decor) = (src.position(), src.decor().clone());
    let mut leaf = old_key.leaf_decor().clone();

    // Create the missing groups; the last one a header of its own, in the
    // style the source group used.
    let mut created = false;
    let mut t: &mut Table = knobs;
    for (i, seg) in new_group.iter().enumerate() {
        if !t.contains_key(seg) {
            let mut n = Table::new();
            let last = i + 1 == new_group.len();
            n.set_implicit(!last);
            created |= last;
            t.insert(seg, Item::Table(n));
        }
        t = t
            .get_mut(seg)
            .and_then(Item::as_table_mut)
            .ok_or("a table on the way is not a plain table")?;
    }
    if emptied {
        if created {
            // Every key of the old table moved to a new group: the new
            // table takes the old one's place and comments.
            if let Some(p) = src_pos {
                t.set_position(p);
            }
            *t.decor_mut() = src_decor;
        } else if let Some(pre) = src_decor.prefix().and_then(|p| p.as_str()) {
            // The old header's comments go with the key.
            let own = leaf.prefix().and_then(|p| p.as_str()).unwrap_or("");
            leaf.set_prefix(format!("{pre}{own}"));
        }
    }
    let renamed = Key::new(new_name.as_str()).with_leaf_decor(leaf);
    t.insert_formatted(&renamed, value);
    if emptied {
        remove_table(knobs, &f.group);
    }
    Ok(())
}

/// `item` times `factor`: an integer value scaled, keeping its decor;
/// anything else only for a factor of 1.
fn scaled(item: Item, factor: i64) -> Result<Item, String> {
    if factor == 1 {
        return Ok(item);
    }
    match item {
        Item::Value(Value::Integer(n)) => {
            let v = n
                .value()
                .checked_mul(factor)
                .ok_or("the scaled value overflows")?;
            let mut out = Value::from(v);
            *out.decor_mut() = n.decor().clone();
            Ok(Item::Value(out))
        }
        _ => Err(format!(
            "its value must be multiplied by {factor} and is not an integer"
        )),
    }
}

fn remove_table(knobs: &mut Table, group: &[String]) {
    if let Some((last, parent)) = group.split_last()
        && let Some(p) = table_at_mut(knobs, parent)
    {
        p.remove(last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The island's bringup `system.toml` before its nros12 hand edit
    /// (simple-autoware-safety-island 75933d4^), trimmed to the knob tables.
    const ISLAND: &str = "\
[system]
rmw = \"zenoh\"

# The pin retired the Kconfig spellings
# and takes them as knob tables.

[image.zephyr.knobs.zephyr] # retired-spelling fixture
# 2026-10-25 memory trim.
heap_size = 94208 # retired

[image.zephyr.knobs.zenoh] # retired-spelling fixture
graph_cache_size = 4096 # retired
# Off.
graph_discovery = false

# Parameter descriptions: none.
[image.zephyr.knobs.params] # retired-spelling fixture
max_param_description_len = 0 # retired

[image.qemu.knobs.zephyr] # retired-spelling fixture
heap_size = 106496 # retired

[image.qemu.knobs.zenoh] # retired-spelling fixture
graph_cache_size = 4096 # retired
graph_discovery = false
";

    const ISLAND_MIGRATED: &str = "\
[system]
rmw = \"zenoh\"

# The pin retired the Kconfig spellings
# and takes them as knob tables.

[image.zephyr.knobs.memory] # retired-spelling fixture
# 2026-10-25 memory trim.
heap_bytes = 94208 # retired

[image.zephyr.knobs.zenoh] # retired-spelling fixture
graph_cache_bytes = 4096 # retired
# Off.
graph_discovery = false

# Parameter descriptions: none.
[image.zephyr.knobs.params] # retired-spelling fixture
max_description_bytes = 0 # retired

[image.qemu.knobs.memory] # retired-spelling fixture
heap_bytes = 106496 # retired

[image.qemu.knobs.zenoh] # retired-spelling fixture
graph_cache_bytes = 4096 # retired
graph_discovery = false
";

    #[test]
    fn the_island_spellings_are_rewritten_in_place() {
        let (out, edits, skipped) = migrate_knob_spellings(ISLAND).unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(out, ISLAND_MIGRATED);
        assert_eq!(edits.len(), 5, "{edits:?}");
        assert_eq!(edits[0].line, 9, "{edits:?}");
        assert_eq!(
            edits[0].path,
            // The retired key, then the one that replaced it.
            "image.zephyr.knobs.zephyr.heap_size -> image.zephyr.knobs.memory.heap_bytes" // retired
        );
    }

    #[test]
    fn an_inline_table_is_reported_for_a_hand_edit() {
        let src = "[image.z.knobs]\nzenoh = { graph_cache_size = 1 }\n";
        let (out, edits, skipped) = migrate_knob_spellings(src).unwrap();
        assert!(edits.is_empty(), "{edits:?}");
        assert_eq!(out, src);
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(skipped[0].contains("not a plain table"), "{skipped:?}");
    }

    #[test]
    fn every_moved_key_is_one_the_refusal_named() {
        let (out, edits, _) = migrate_knob_spellings(ISLAND).unwrap();
        for e in &edits {
            let (from, to) = e.path.split_once(" -> ").unwrap();
            let (table, key) = from.split_at(from.find(".knobs.").unwrap() + 6);
            let refusal =
                nros_zephyr_build::retired_toml_refusal(table, &key[1..]).expect("refused");
            let (tg, tn) = to.rsplit_once('.').unwrap();
            assert!(
                refusal.contains(&format!("`[{tg}] {tn}`")),
                "{refusal} / {to}"
            );
        }
        // The migrated text holds no spelling a configure refuses.
        let doc: DocumentMut = out.parse().unwrap();
        for knobs in knobs_tables(doc.as_table()) {
            let t = table_at(doc.as_table(), &knobs).unwrap();
            let mut found = Vec::new();
            collect(&out, t, &knobs, &mut Vec::new(), &mut found);
            assert!(
                found.is_empty(),
                "{:?}",
                found.iter().map(Found::key).collect::<Vec<_>>()
            );
        }
    }

    /// Each image's knobs through the configure's own reader
    /// (`leaf_settings::app_rung`, the APP rung that refuses a retired
    /// spelling): refused before the migration, accepted after it.
    #[test]
    fn the_configure_refuses_the_input_and_accepts_the_output() {
        use std::collections::BTreeMap;
        let rung = |text: &str, id: &str| {
            let doc: toml::Table = text.parse().unwrap();
            let t = doc["image"][id]["knobs"].as_table().unwrap();
            let knobs = nros_orchestration_ir::leaf_system::flatten_knobs(t, "knobs").unwrap();
            crate::cmd::leaf_settings::app_rung(Some(id), &knobs, &BTreeMap::new(), None)
        };
        let (out, _, _) = migrate_knob_spellings(ISLAND).unwrap();
        for id in ["zephyr", "qemu"] {
            let before = rung(ISLAND, id).expect_err("the retired spellings are refused");
            assert!(
                format!("{before}").contains("is retired: write"),
                "{before}"
            );
            let after = rung(&out, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(after["NROS_ZENOH_GRAPH_CACHE_BYTES"], "4096", "{after:?}");
            assert!(after.contains_key("NROS_MEMORY_HEAP_BYTES"), "{after:?}");
        }
    }

    #[test]
    fn nothing_retired_is_byte_identical() {
        let (out, edits, skipped) = migrate_knob_spellings(ISLAND_MIGRATED).unwrap();
        assert!(
            edits.is_empty() && skipped.is_empty(),
            "{edits:?} {skipped:?}"
        );
        assert_eq!(out, ISLAND_MIGRATED);
    }

    #[test]
    fn a_unit_change_scales_the_value() {
        let src = "[image.f.knobs.freertos]\nheap_kb = 64 # arena\n";
        let (out, edits, skipped) = migrate_knob_spellings(src).unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(edits.len(), 1);
        assert_eq!(out, "[image.f.knobs.memory]\nheap_bytes = 65536 # arena\n");
    }

    #[test]
    fn a_nested_group_and_the_defaults_table_are_migrated() {
        let src = "[image_defaults.knobs.zenoh.wire]\nfrag_max_size = 2048\n";
        let (out, edits, _) = migrate_knob_spellings(src).unwrap();
        assert_eq!(edits.len(), 1, "{edits:?}");
        let doc: toml::Table = out.parse().unwrap();
        assert_eq!(
            doc["image_defaults"]["knobs"]["zenoh"]["frag_max_bytes"].as_integer(),
            Some(2048),
            "{out}"
        );
        assert!(!out.contains("frag_max_size"), "{out}");
    }

    #[test]
    fn a_key_already_set_under_the_new_name_is_left_for_a_hand_edit() {
        let src = "[image.z.knobs.zenoh]\ngraph_cache_size = 1\ngraph_cache_bytes = 2\n";
        let (out, edits, skipped) = migrate_knob_spellings(src).unwrap();
        assert!(edits.is_empty(), "{edits:?}");
        assert_eq!(out, src);
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(skipped[0].contains("already set"), "{skipped:?}");
    }

    #[test]
    fn a_moved_key_joins_an_existing_group() {
        let src = "[image.z.knobs.zephyr]\nheap_size = 1\n\n[image.z.knobs.memory]\nother = 2\n";
        let (out, edits, _) = migrate_knob_spellings(src).unwrap();
        assert_eq!(edits.len(), 1, "{edits:?}");
        let doc: toml::Table = out.parse().unwrap();
        let mem = &doc["image"]["z"]["knobs"]["memory"];
        assert_eq!(mem["heap_bytes"].as_integer(), Some(1), "{out}");
        assert_eq!(mem["other"].as_integer(), Some(2), "{out}");
        assert!(doc["image"]["z"]["knobs"].get("zephyr").is_none(), "{out}");
    }
}
