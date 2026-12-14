//! Every enum a level file can carry spells its values with a snake_case wire
//! name, never the Rust variant name nor another case.
//!
//! The level files are read outside Rust (the `nros rt` views, and later
//! other tools), so a renamed variant must not change a file, and one file
//! must not mix spellings. A list of enums to check goes stale the day a
//! field gains a new one, so this walks the types instead: from the four
//! levels' roots, through every serialised field, to every enum reached, and
//! checks each value's name as serde writes it, and that an enum whose
//! values carry data is tagged by `kind` (one key for every enum, so a
//! reader looks in one place).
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
    /// `tag = "k"`: internally tagged by key `k`.
    tag: Option<String>,
    /// `untagged`.
    untagged: bool,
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
                "tag" => s.tag = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "untagged" => s.untagged = true,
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

/// Per file, the names its `use` items bring in, each with the module it
/// names (`use crate::rta::Outcome` gives `Outcome` -> `rta`).
type Uses = BTreeMap<PathBuf, BTreeMap<String, String>>;

fn uses_of(tree: &syn::UseTree, module: Option<&str>, out: &mut BTreeMap<String, String>) {
    match tree {
        syn::UseTree::Path(p) => uses_of(&p.tree, Some(&p.ident.to_string()), out),
        syn::UseTree::Name(n) => {
            if let Some(m) = module {
                out.insert(n.ident.to_string(), m.to_string());
            }
        }
        syn::UseTree::Rename(r) => {
            if let Some(m) = module {
                out.insert(r.rename.to_string(), m.to_string());
            }
        }
        syn::UseTree::Group(g) => g.items.iter().for_each(|i| uses_of(i, module, out)),
        syn::UseTree::Glob(_) => {}
    }
}

/// The module a source file is: its stem, or its directory for `mod.rs`.
fn module_of(file: &Path) -> String {
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if stem == "mod" {
        file.parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string()
    } else {
        stem.to_string()
    }
}

fn sources() -> (BTreeMap<String, Vec<(PathBuf, Def)>>, Uses) {
    let mut defs = BTreeMap::new();
    let mut uses = Uses::new();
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
                let used = uses.entry(path.clone()).or_default();
                for item in &file.items {
                    if let Item::Use(u) = item {
                        uses_of(&u.tree, None, used);
                    }
                }
                collect(file.items, &path, &mut defs);
            }
        }
    }
    (defs, uses)
}

/// A type name a field mentions, with the module its path names, if any
/// (`rta::Outcome` -> `rta`).
struct Mention {
    name: String,
    module: Option<String>,
}

/// Every type name `ty` mentions, generic arguments included.
fn names(ty: &Type, out: &mut Vec<Mention>) {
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
            let segs: Vec<_> = p.path.segments.iter().collect();
            if let Some(last) = segs.last() {
                out.push(Mention {
                    name: last.ident.to_string(),
                    module: segs.len().checked_sub(2).map(|i| segs[i].ident.to_string()),
                });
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

fn field_types(fields: &Fields, out: &mut Vec<Mention>) {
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
    let (defs, uses) = sources();
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<(Mention, Option<PathBuf>)> = ROOTS
        .iter()
        .map(|r| {
            let m = Mention {
                name: r.to_string(),
                module: None,
            };
            (m, None)
        })
        .collect();
    let mut enums = 0;
    let mut bad = Vec::new();
    let mut foreign = BTreeSet::new();
    for root in ROOTS {
        assert!(
            defs.contains_key(*root),
            "the root `{root}` is in the sources"
        );
    }
    while let Some((mention, from)) = queue.pop_front() {
        let name = mention.name;
        let Some(all) = defs.get(&name) else {
            if !NOT_OURS.contains(&name.as_str()) && !RLM_CHECKED.contains(&name.as_str()) {
                foreign.insert(name);
            }
            continue;
        };
        // A name defined more than once (`Outcome`) resolves as the compiler
        // would: the module its path names, else the referring file's own
        // definition, else the module its `use` names. When none of those
        // decides, every definition is checked, which can only check more
        // than the levels carry, never less.
        let module = mention.module.or_else(|| {
            let from = from.as_ref()?;
            if all.iter().any(|(f, _)| f == from) {
                Some(module_of(from))
            } else {
                uses.get(from)?.get(&name).cloned()
            }
        });
        let picked: Vec<_> = all
            .iter()
            .filter(|(f, _)| module.as_ref().is_none_or(|m| module_of(f) == *m))
            .collect();
        let candidates = if picked.is_empty() {
            all.iter().collect()
        } else {
            picked
        };
        for (file, def) in candidates {
            if !seen.insert((file.clone(), name.clone())) {
                continue;
            }
            let mut next = Vec::new();
            match def {
                Def::Struct(s) => {
                    let attrs = serde_attrs(&s.attrs);
                    match attrs.into {
                        Some(into) => next.push(Mention {
                            name: into,
                            module: None,
                        }),
                        None => field_types(&s.fields, &mut next),
                    }
                }
                Def::Enum(e) => {
                    enums += 1;
                    let attrs = serde_attrs(&e.attrs);
                    // A value with data is an object whose `kind` names it:
                    // one key for every enum, so a reader looks in one place.
                    let has_data = e.variants.iter().any(|v| !v.fields.is_empty());
                    match (&attrs.tag, attrs.untagged || attrs.into.is_some()) {
                        (Some(tag), _) if tag != "kind" => bad.push(format!(
                            "{}: {} is tagged \"{tag}\", not \"kind\"",
                            file.display(),
                            e.ident
                        )),
                        (None, false) if has_data => bad.push(format!(
                            "{}: {} has variants with data and no `tag = \"kind\"` (a tuple \
                             variant cannot take one: make it a struct variant)",
                            file.display(),
                            e.ident
                        )),
                        _ => {}
                    }
                    if let Some(into) = attrs.into {
                        next.push(Mention {
                            name: into,
                            module: None,
                        });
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
            queue.extend(next.into_iter().map(|m| (m, Some(file.clone()))));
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
        "enums a level file carries whose wire names break the rule (give the enum \
         `#[serde(rename_all = \"snake_case\")]`, plus `tag = \"kind\"` when a variant \
         carries data):\n  {}",
        bad.join("\n  ")
    );
}
