//! An `.idl` type lowers to the same `.msg` AST as the `.msg` it was generated
//! from.
//!
//! Every sample under `tests/idl_samples/` is a pair `rosidl_adapter` made:
//! the `.msg` / `.srv` / `.action` ROS installs, and the `.idl` it generated
//! from it. So parsing the one and lowering the other must agree, up to what
//! the translation itself loses or respells:
//!
//! - a `.msg` `char` is written `uint8` in IDL (the same on the wire);
//! - a `.msg` names a same-package type with no package, IDL always scopes it;
//! - a float's default may be written `0` in the `.msg` and `0.0` in IDL;
//! - the `.msg` parser keeps a string literal's escapes (`Hello\'world!`)
//!   where IDL holds the value (`Hello'world!`).
//!
//! Everything else must match field for field, constant for constant, default
//! for default.

use std::path::{Path, PathBuf};

use rosidl_parser::{
    Action, FieldType, Message, PrimitiveType, Service,
    ast::ConstantValue,
    idl::{lower_action, lower_message, lower_service, parse_idl_file},
    parse_action, parse_message, parse_service,
};

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/idl_samples")
}

/// Every `(package, kind, stem)` with both an `.idl` and its source.
fn pairs() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for pkg in std::fs::read_dir(samples()).unwrap().flatten() {
        if !pkg.path().is_dir() {
            continue;
        }
        let pkg_name = pkg.file_name().to_string_lossy().into_owned();
        for kind in ["msg", "srv", "action"] {
            let dir = pkg.path().join(kind);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for f in entries.flatten() {
                let path = f.path();
                if path.extension().and_then(|e| e.to_str()) != Some("idl") {
                    continue;
                }
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                if dir.join(format!("{stem}.{kind}")).is_file() {
                    out.push((pkg_name.clone(), kind.to_string(), stem));
                }
            }
        }
    }
    out.sort();
    out
}

fn norm_type(t: &FieldType, pkg: &str) -> FieldType {
    match t {
        FieldType::Primitive(PrimitiveType::Char) => FieldType::Primitive(PrimitiveType::UInt8),
        FieldType::Array { element_type, size } => FieldType::Array {
            element_type: Box::new(norm_type(element_type, pkg)),
            size: *size,
        },
        FieldType::Sequence { element_type } => FieldType::Sequence {
            element_type: Box::new(norm_type(element_type, pkg)),
        },
        FieldType::BoundedSequence {
            element_type,
            max_size,
        } => FieldType::BoundedSequence {
            element_type: Box::new(norm_type(element_type, pkg)),
            max_size: *max_size,
        },
        FieldType::NamespacedType { package, name } => FieldType::NamespacedType {
            package: Some(package.clone().unwrap_or_else(|| pkg.to_string())),
            name: name.clone(),
        },
        other => other.clone(),
    }
}

fn is_float(t: &FieldType) -> bool {
    match t {
        FieldType::Primitive(PrimitiveType::Float32 | PrimitiveType::Float64) => true,
        FieldType::Array { element_type, .. }
        | FieldType::Sequence { element_type }
        | FieldType::BoundedSequence { element_type, .. } => is_float(element_type),
        _ => false,
    }
}

fn unescape(s: &str) -> String {
    s.replace("\\'", "'").replace("\\\"", "\"")
}

fn norm_value(v: &ConstantValue, float: bool) -> ConstantValue {
    match v {
        ConstantValue::Integer(i) if float => ConstantValue::Float(*i as f64),
        ConstantValue::UInteger(u) if i64::try_from(*u).is_ok() => {
            norm_value(&ConstantValue::Integer(*u as i64), float)
        }
        ConstantValue::String(s) => ConstantValue::String(unescape(s)),
        ConstantValue::Array(items) => {
            ConstantValue::Array(items.iter().map(|i| norm_value(i, float)).collect())
        }
        other => other.clone(),
    }
}

fn norm(m: &Message, pkg: &str) -> Message {
    let mut m = m.clone();
    for f in &mut m.fields {
        let float = is_float(&f.field_type);
        f.field_type = norm_type(&f.field_type, pkg);
        f.default_value = f.default_value.as_ref().map(|v| norm_value(v, float));
    }
    for c in &mut m.constants {
        let float = is_float(&c.constant_type);
        c.constant_type = norm_type(&c.constant_type, pkg);
        c.value = norm_value(&c.value, float);
    }
    m
}

fn norm_service(s: &Service, pkg: &str) -> Service {
    Service {
        request: norm(&s.request, pkg),
        response: norm(&s.response, pkg),
    }
}

fn norm_action(a: &Action, pkg: &str) -> Action {
    let mut a = a.clone();
    a.spec.goal = norm(&a.spec.goal, pkg);
    a.spec.result = norm(&a.spec.result, pkg);
    a.spec.feedback = norm(&a.spec.feedback, pkg);
    a
}

#[test]
fn every_idl_sample_lowers_to_what_its_source_parses_to() {
    let pairs = pairs();
    assert_eq!(
        pairs.len(),
        18,
        "the committed samples, each beside its source: {pairs:?}"
    );
    for (pkg, kind, stem) in &pairs {
        let dir = samples().join(pkg).join(kind);
        let idl_text = std::fs::read_to_string(dir.join(format!("{stem}.idl"))).unwrap();
        let src = std::fs::read_to_string(dir.join(format!("{stem}.{kind}"))).unwrap();
        let idl = parse_idl_file(&idl_text)
            .unwrap_or_else(|e| panic!("{pkg}/{kind}/{stem}.idl does not parse: {e:?}"));
        let what = format!("{pkg}/{kind}/{stem}");
        match kind.as_str() {
            "msg" => {
                let lowered = lower_message(&idl, stem).unwrap_or_else(|e| panic!("{what}: {e}"));
                let parsed = parse_message(&src).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(norm(&lowered, pkg), norm(&parsed, pkg), "{what}");
            }
            "srv" => {
                let lowered = lower_service(&idl, stem).unwrap_or_else(|e| panic!("{what}: {e}"));
                let parsed = parse_service(&src).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(
                    norm_service(&lowered, pkg),
                    norm_service(&parsed, pkg),
                    "{what}"
                );
            }
            _ => {
                let lowered = lower_action(&idl, stem).unwrap_or_else(|e| panic!("{what}: {e}"));
                let parsed = parse_action(&src).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(
                    norm_action(&lowered, pkg),
                    norm_action(&parsed, pkg),
                    "{what}"
                );
            }
        }
    }
}

#[test]
fn what_has_no_msg_spelling_is_refused_by_name() {
    let idl = parse_idl_file(
        "module p { module msg { typedef long long__2__3[2][3]; \
         struct M { long__2__3 grid; }; }; };",
    )
    .expect("parses");
    let err = lower_message(&idl, "M").expect_err("a 2-D array has no .msg spelling");
    assert!(
        err.to_string().contains("grid") && err.to_string().contains("multi-dimensional"),
        "{err}"
    );
    let chr = parse_idl_file("module p { module msg { struct C { char c; }; }; };").unwrap();
    let err = lower_message(&chr, "C").expect_err("IDL char is not the .msg char");
    assert!(err.to_string().contains("`c`"), "{err}");
    let missing = lower_message(&idl, "Absent").expect_err("no such struct");
    assert!(missing.to_string().contains("Absent"), "{missing}");
}

/// The one reader generators call reads an `.idl` by the folder it sits in and
/// gives what it gives for the source beside it.
#[test]
fn the_file_reader_reads_an_idl_as_its_source() {
    use rosidl_parser::{Interface, load_interface_file};
    for (pkg, kind, stem) in pairs() {
        let dir = samples().join(&pkg).join(&kind);
        let (idl_name, idl) =
            load_interface_file(&dir.join(format!("{stem}.idl"))).unwrap_or_else(|e| panic!("{e}"));
        let (src_name, src) = load_interface_file(&dir.join(format!("{stem}.{kind}")))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(idl_name, src_name);
        let same = match (&idl, &src) {
            (Interface::Message(a), Interface::Message(b)) => norm(a, &pkg) == norm(b, &pkg),
            (Interface::Service(a), Interface::Service(b)) => {
                norm_service(a, &pkg) == norm_service(b, &pkg)
            }
            (Interface::Action(a), Interface::Action(b)) => {
                norm_action(a, &pkg) == norm_action(b, &pkg)
            }
            _ => false,
        };
        assert!(same, "{pkg}/{kind}/{stem}: {idl:?} vs {src:?}");
    }
}
