// GitHub #7683.
//! The launch variants of a source-metadata sidecar, read by
//! every reader that has no instance's launch values to pick one with.
//!
//! A component whose launch instances resolve to two or more value sets is
//! probed once per set, into `<dir>/<component>.variants/<id>.json`, and its
//! `<component>.json` is a copy of one of them carrying
//! `variants: { ids, copy_of, dominates }`. When `dominates` is true that copy
//! is at least as large as every variant in every entity kind, so it stands
//! for all of them. When it is false it does NOT: a reader that took it alone
//! would under-count some kind for some image.
//!
//! So a reader with no instance values (the workspace-scope CLI readers, the
//! `nros::main!` macro) reads [`component_documents`]: the top file when it
//! stands for every variant, else EVERY variant it lists, for the reader to
//! fold with its own per-kind rule (a max, a union). A listed variant that is
//! missing or unreadable is an error, never a fall-back to the copy. Both the
//! CLI and the macro call this, so they cannot read two different sets.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// `<dir>/<component>.variants/` for the sidecar `top`.
pub fn variants_dir(top: &Path) -> PathBuf {
    let stem = top
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    top.with_file_name(format!("{stem}.variants"))
}

/// The sidecar of launch variant `id` of the component whose sidecar is `top`.
pub fn variant_sidecar_path(top: &Path, id: &str) -> PathBuf {
    variants_dir(top).join(format!("{id}.json"))
}

/// The variant ids `top` lists, and whether its copy stands for all of them;
/// `None` when it lists none.
pub fn listed_variants(top: &Value) -> Option<(Vec<String>, bool)> {
    let v = top.get("variants").filter(|v| !v.is_null())?;
    let ids = v
        .get("ids")?
        .as_array()?
        .iter()
        .filter_map(|i| i.as_str().map(str::to_string))
        .collect();
    let dominates = v.get("dominates").and_then(Value::as_bool).unwrap_or(false);
    Some((ids, dominates))
}

/// The documents a reader with no instance values must fold for the sidecar
/// `top` (parsed as `doc`): `[(top, doc)]` when it lists no variants or its
/// copy dominates them, else every listed variant's. `Err` names the component
/// file and the variant whose sidecar is missing or does not parse.
pub fn component_documents(top: &Path, doc: Value) -> Result<Vec<(PathBuf, Value)>, String> {
    let Some((ids, dominates)) = listed_variants(&doc) else {
        return Ok(vec![(top.to_path_buf(), doc)]);
    };
    if dominates {
        return Ok(vec![(top.to_path_buf(), doc)]);
    }
    ids.iter()
        .map(|id| {
            let path = variant_sidecar_path(top, id);
            let raw = std::fs::read_to_string(&path).map_err(|e| {
                format!(
                    "{}: its launch variants differ in structure, so every one is read, and \
                     variant `{id}` ({}) cannot be read: {e}; re-run `nros configure`",
                    top.display(),
                    path.display()
                )
            })?;
            let value = serde_json::from_str(&raw).map_err(|e| {
                format!(
                    "{}: launch variant `{id}` ({}) does not parse: {e}",
                    top.display(),
                    path.display()
                )
            })?;
            Ok((path, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, v: &Value) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v.to_string()).unwrap();
    }

    /// A component file whose copy dominates stands alone; one that does not
    /// is replaced by every variant; a missing variant is an error naming it.
    #[test]
    fn a_non_dominating_component_file_is_read_as_its_variants() {
        let dir = std::env::temp_dir().join(format!("nros-ir-variants-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let top = dir.join("metadata/c.json");
        let doc = |dominates: bool| serde_json::json!({"variants": {"ids": ["aaa", "bbb"], "copy_of": "aaa", "dominates": dominates}});
        assert_eq!(component_documents(&top, doc(true)).unwrap().len(), 1);
        assert_eq!(
            component_documents(&top, serde_json::json!({})).unwrap()[0].0,
            top
        );
        write(
            &variant_sidecar_path(&top, "aaa"),
            &serde_json::json!({"n": 1}),
        );
        let err = component_documents(&top, doc(false)).unwrap_err();
        assert!(err.contains("bbb") && err.contains("c.json"), "{err}");
        write(
            &variant_sidecar_path(&top, "bbb"),
            &serde_json::json!({"n": 2}),
        );
        let got = component_documents(&top, doc(false)).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].1["n"], 2);
        assert!(got.iter().all(|(p, _)| p != &top), "never the copy");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
