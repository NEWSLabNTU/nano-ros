//! Every enum a level file can carry spells its values with a snake_case wire
//! name, never the Rust variant name nor another case.
//!
//! The level files are read outside Rust (the `nros rt` views, and later
//! other tools), so a renamed variant must not change a file, and one file
//! must not mix spellings. A list of enums to check goes stale the day a
//! field gains a new one, so this walks the types instead: from the four
//! levels' roots, through every serialised field, to every enum reached, and
//! checks each value's name as serde writes it.
//
// RFC-0151 D7; #6669.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

use syn::{Attribute, Fields, GenericArgument, Item, PathArguments, Type};

/// The types the four level files serialise: the timing, dispatch and
/// realized levels, and the report's response-time verdicts (the rest of
/// the report is built as JSON by hand in `emit.rs`).
const ROOTS: &[&str] = &["Tir", "Dir", "Rir", "CoreVerdicts"];

/// The sources the roots and everything they hold are defined in.
const SOURCES: &[&str] = &["../../core/nros-orchestration-ir/src", "../nros-rt-ir/src"];

/// Names a field type may mention that are not ours: std containers and
/// scalars, and nothing else. A name outside our sources and outside this
/// list is a type from another crate, which this walk cannot see into, so it
/// fails rather than passing unread.
const NOT_OURS: &[&str] = &[
    "String", "str", "Vec", "Option", "Box", "BTreeMap", "BTreeSet", "HashMap", "HashSet", "bool",
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "char",
];

/// Types from `ros-launch-manifest-model` a level carries. That crate is
/// the format's destination and spells its enums snake_case itself
/// (`#[serde(rename_all = "snake_case")]` on each, read at its pinned tag);
/// this walk cannot read another crate's source without running cargo, so
/// they are named here. A new foreign type still fails until someone reads
/// it and adds it.
const RLM_CHECKED: &[&str] = &["FaultKind", "LevelRole"];

#[derive(Default)]
struct Serde {
    rename: Option<String>,
    rename_all: Option<String>,
    skip: bool,
    /// `into = "T"`: serialised as `T`.
    into: Option<String>,
}

fn serde_attrs(attrs: &[Attribute]) -> Serde {
    let mut s = Serde::default();
    for a in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        a.parse_nested_meta(|m| {
            let name = m
                .path
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            match name.as_str() {
                "rename" | "rename_all" => {
                    // `rename_all = "x"` or `rename_all(serialize = "x", ..)`.
                    let v = if m.input.peek(syn::Token![=]) {
                        Some(m.value()?.parse::<syn::LitStr>()?.value())
                    } else {
                        let mut ser = None;
                        m.parse_nested_meta(|inner| {
                            let v = inner.value()?.parse::<syn::LitStr>()?.value();
                            if inner.path.is_ident("serialize") {
                                ser = Some(v);
                            }
                            Ok(())
                        })?;
                        ser
                    };
                    if name == "rename" {
                        s.rename = v;
                    } else {
                        s.rename_all = v;
                    }
                }
                "skip" | "skip_serializing" => s.skip = true,
                "into" => s.into = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                _ => {
                    // Any other key: consume its value, if it has one.
                    if m.input.peek(syn::Token![=]) {
                        let _: syn::Expr = m.value()?.parse()?;
                    } else if m.input.peek(syn::token::Paren) {
                        m.parse_nested_meta(|inner| {
                            if inner.input.peek(syn::Token![=]) {
                                let _: syn::Expr = inner.value()?.parse()?;
                            }
                            Ok(())
                        })?;
                    }
                }
            }
            Ok(())
        })
        .expect("a serde attribute parses");
    }
    s
}

fn derives_serialize(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("derive")
            && quote_tokens(a)
                .split([',', '(', ')', ' ', ':'])
                .any(|t| t == "Serialize")
    })
}

fn quote_tokens(a: &Attribute) -> String {
    match &a.meta {
        syn::Meta::List(l) => l.tokens.to_string(),
        _ => String::new(),
    }
}

fn is_test_cfg(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("cfg") && quote_tokens(a).contains("test"))
}

/// One serialised type definition.
enum Def {
    Struct(syn::ItemStruct),
    Enum(syn::ItemEnum),
}

fn collect(items: Vec<Item>, file: &Path, defs: &mut BTreeMap<String, Vec<(PathBuf, Def)>>) {
    for item in items {
        match item {
            Item::Struct(s) if derives_serialize(&s.attrs) => defs
                .entry(s.ident.to_string())
                .or_default()
                .push((file.to_path_buf(), Def::Struct(s))),
            Item::Enum(e) if derives_serialize(&e.attrs) => defs
                .entry(e.ident.to_string())
                .or_default()
                .push((file.to_path_buf(), Def::Enum(e))),
            Item::Mod(m) if !is_test_cfg(&m.attrs) => {
                if let Some((_, items)) = m.content {
                    collect(items, file, defs);
                }
            }
            _ => {}
        }
    }
}

fn sources() -> BTreeMap<String, Vec<(PathBuf, Def)>> {
    let mut defs = BTreeMap::new();
    let mut dirs: Vec<PathBuf> = SOURCES
        .iter()
        .map(|d| Path::new(env!("CARGO_MANIFEST_DIR")).join(d))
        .collect();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().is_some_and(|n| n != "tests.rs")
            {
                let file = syn::parse_file(&std::fs::read_to_string(&path).expect("a source"))
                    .unwrap_or_else(|e| panic!("{} parses: {e}", path.display()));
                collect(file.items, &path, &mut defs);
            }
        }
    }
    defs
}

/// Every type name `ty` mentions, generic arguments included.
fn names(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Path(p) => {
            for seg in &p.path.segments {
                if let PathArguments::AngleBracketed(args) = &seg.arguments {
                    for a in &args.args {
                        if let GenericArgument::Type(t) = a {
                            names(t, out);
                        }
                    }
                }
            }
            if let Some(last) = p.path.segments.last() {
                out.push(last.ident.to_string());
            }
        }
        Type::Reference(r) => names(&r.elem, out),
        Type::Tuple(t) => t.elems.iter().for_each(|e| names(e, out)),
        Type::Array(a) => names(&a.elem, out),
        Type::Slice(s) => names(&s.elem, out),
        Type::Paren(p) => names(&p.elem, out),
        _ => panic!("a field type this walk does not read (a macro, `impl Trait` or a fn pointer)"),
    }
}

fn field_types(fields: &Fields, out: &mut Vec<String>) {
    for f in fields {
        if !serde_attrs(&f.attrs).skip {
            names(&f.ty, out);
        }
    }
}

/// `ident` as serde writes it under `rename_all`.
fn renamed(ident: &str, rename_all: Option<&str>) -> Result<String, String> {
    let words = || {
        let mut w = String::new();
        for (i, c) in ident.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                w.push('_');
            }
            w.push(c.to_ascii_lowercase());
        }
        w
    };
    match rename_all {
        None => Ok(ident.to_string()),
        Some("snake_case") => Ok(words()),
        Some("kebab-case") => Ok(words().replace('_', "-")),
        Some("lowercase") => Ok(ident.to_ascii_lowercase()),
        Some(other) => Err(format!("rename_all = \"{other}\"")),
    }
}

fn is_snake(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[test]
fn every_enum_a_level_carries_has_snake_case_wire_names() {
    let defs = sources();
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<String> = ROOTS.iter().map(ToString::to_string).collect();
    let mut enums = 0;
    let mut bad = Vec::new();
    let mut foreign = BTreeSet::new();
    for root in ROOTS {
        assert!(
            defs.contains_key(*root),
            "the root `{root}` is in the sources"
        );
    }
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(candidates) = defs.get(&name) else {
            if !NOT_OURS.contains(&name.as_str()) && !RLM_CHECKED.contains(&name.as_str()) {
                foreign.insert(name);
            }
            continue;
        };
        // A name defined twice (`Outcome`): check every definition, which
        // can only check more than the levels carry, never less.
        for (file, def) in candidates {
            let mut next = Vec::new();
            match def {
                Def::Struct(s) => {
                    let attrs = serde_attrs(&s.attrs);
                    match attrs.into {
                        Some(into) => next.push(into),
                        None => field_types(&s.fields, &mut next),
                    }
                }
                Def::Enum(e) => {
                    enums += 1;
                    let attrs = serde_attrs(&e.attrs);
                    if let Some(into) = attrs.into {
                        next.push(into);
                    } else {
                        for v in &e.variants {
                            let va = serde_attrs(&v.attrs);
                            if va.skip {
                                continue;
                            }
                            // An explicit per-variant rename is a wire name
                            // chosen on purpose (`Rule`'s `"S1.R4"`), so a
                            // renamed variant cannot move it.
                            if va.rename.is_none() {
                                match renamed(&v.ident.to_string(), attrs.rename_all.as_deref()) {
                                    Ok(w) if is_snake(&w) => {}
                                    Ok(w) => bad.push(format!(
                                        "{}: {}::{} is written \"{w}\"",
                                        file.display(),
                                        e.ident,
                                        v.ident
                                    )),
                                    Err(why) => bad.push(format!(
                                        "{}: {} has {why}",
                                        file.display(),
                                        e.ident
                                    )),
                                }
                            }
                            field_types(&v.fields, &mut next);
                        }
                    }
                }
            }
            queue.extend(next);
        }
    }
    assert!(
        enums >= 10,
        "the walk reached only {enums} enums from {ROOTS:?}: it is not reading the levels' types"
    );
    assert!(
        foreign.is_empty(),
        "the levels carry types from outside the walked sources, which this test cannot read: \
         {foreign:?}. Walk their crate too, or add a std name to NOT_OURS."
    );
    assert!(
        bad.is_empty(),
        "enum values a level file carries without a snake_case wire name (give the enum \
         `#[serde(rename_all = \"snake_case\")]`, plus `tag = \"kind\"` when a variant \
         carries data):\n  {}",
        bad.join("\n  ")
    );
}
