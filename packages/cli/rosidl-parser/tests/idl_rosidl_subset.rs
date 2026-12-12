//! The rosidl IDL subset (RFC-0152 D4): what `rosidl_adapter` writes for a
//! `.msg`/`.srv`/`.action`, and what a hand-written `.idl` package may use.
//! Each sample below is the shape of a file ROS installs; a construct outside
//! the subset is refused naming its line and the construct.

use rosidl_parser::{IdlType, parse_idl_file};

/// `#include` lines precede the modules in every generated `.idl` that names
/// another type; rosidl reads them for dependencies only.
#[test]
fn include_lines_are_read_past() {
    let f = parse_idl_file(
        "// generated from rosidl_adapter/resource/msg.idl.em\n\
         #include \"builtin_interfaces/msg/Time.idl\"\n\
         #include \"std_msgs/msg/Header.idl\"\n\
         \n\
         module pkg {\n  module msg {\n    struct Stamped {\n      std_msgs::msg::Header header;\n    };\n  };\n};\n",
    )
    .expect("an #include line is part of the subset");
    let s = &f.module.modules[0].structs[0];
    assert_eq!(s.name, "Stamped");
    assert_eq!(
        s.members[0].member_type,
        IdlType::Scoped(vec!["std_msgs".into(), "msg".into(), "Header".into()])
    );
}

/// A fixed-size array is written as a typedef and used by its alias.
#[test]
fn a_typedef_alias_resolves_to_its_array_type() {
    let f = parse_idl_file(
        "module rosgraph_msgs {\n  module msg {\n    typedef uint8 uint8__32[32];\n\
         \x20   @verbatim (language=\"comment\", text=\n      \"RIHS spec version\")\n\
         \x20   struct TypeHash {\n      @default (value=1)\n      uint8 version;\n\n\
         \x20     uint8__32 value;\n    };\n  };\n};\n",
    )
    .expect("a typedef is part of the subset");
    let s = &f.module.modules[0].structs[0];
    let value = s.members.iter().find(|m| m.name == "value").unwrap();
    assert_eq!(
        value.member_type,
        IdlType::Array(
            Box::new(IdlType::Primitive(rosidl_parser::IdlPrimitiveType::Uint8)),
            vec![32]
        )
    );
}

/// A constant may carry a `@verbatim` comment, the first one included.
#[test]
fn an_annotated_constant_is_read() {
    let f = parse_idl_file(
        "module pkg {\n  module msg {\n    module Status_Constants {\n\
         \x20     @verbatim (language=\"comment\", text=\n        \"first\")\n\
         \x20     const uint16 UNKNOWN = 50000;\n\
         \x20     @verbatim (language=\"comment\", text=\n        \"warning code\")\n\
         \x20     const uint16 DEPRECATED = 60000;\n    };\n\
         \x20   struct Status {\n      uint16 code;\n    };\n  };\n};\n",
    )
    .expect("an annotated constant is part of the subset");
    let m = &f.module.modules[0];
    let names: Vec<&str> = m.constant_modules[0]
        .constants
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["UNKNOWN", "DEPRECATED"]);
    assert_eq!(m.structs[0].name, "Status");
}

/// rosidl names a field after a keyword when the `.msg` did
/// (`sequence<int32> sequence;` in every Fibonacci action).
#[test]
fn a_member_may_be_named_like_a_keyword() {
    let f = parse_idl_file(
        "module test_msgs {\n  module action {\n    struct Fibonacci_Result {\n\
         \x20     sequence<int32> sequence;\n    };\n  };\n};\n",
    )
    .expect("a keyword-named member is part of the subset");
    let s = &f.module.modules[0].structs[0];
    assert_eq!(s.members[0].name, "sequence");
}

/// Outside the subset: refused, naming the line and the construct.
#[test]
fn a_construct_outside_the_subset_is_refused_by_name_and_line() {
    for (src, line, construct) in [
        (
            "module p {\n  module msg {\n    union U switch (long) { case 1: long a; };\n  };\n};\n",
            3,
            "union",
        ),
        (
            "module p {\n  module msg {\n    interface I { };\n  };\n};\n",
            3,
            "interface",
        ),
        ("#define N 3\nmodule p { };\n", 1, "#define"),
    ] {
        let e = parse_idl_file(src).expect_err(construct);
        assert_eq!(e.line, line, "{construct}: {e}");
        assert!(
            e.message.contains(&format!("`{construct}`")),
            "{construct}: {e}"
        );
        assert!(
            e.message.contains("outside the rosidl IDL subset"),
            "{construct}: {e}"
        );
    }
}

/// A lexer error carries its own position, not line 1.
#[test]
fn an_unexpected_character_names_its_line() {
    let e = parse_idl_file("module p {\n  module msg {\n    struct S { long a$; };\n  };\n};\n")
        .expect_err("`$` is not IDL");
    assert_eq!(e.line, 3, "{e}");
}

/// Every committed sample (files ROS installs; see `idl_samples/README.md`)
/// parses, and every struct in it keeps its members.
#[test]
fn every_installed_sample_parses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/idl_samples");
    let mut seen = 0;
    for pkg in std::fs::read_dir(&root).unwrap().flatten() {
        if !pkg.path().is_dir() {
            continue;
        }
        for kind in std::fs::read_dir(pkg.path()).unwrap().flatten() {
            for file in std::fs::read_dir(kind.path()).unwrap().flatten() {
                let path = file.path();
                // The `.msg` / `.srv` / `.action` beside each `.idl` is its
                // source (`idl_lowering_equivalence.rs` reads it).
                if path.extension().and_then(|e| e.to_str()) != Some("idl") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                let f = parse_idl_file(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let kind_module = &f.module.modules[0];
                assert!(
                    !kind_module.structs.is_empty(),
                    "{}: no struct",
                    path.display()
                );
                for s in &kind_module.structs {
                    assert!(
                        !s.members.is_empty(),
                        "{}: `{}` has no members",
                        path.display(),
                        s.name
                    );
                }
                seen += 1;
            }
        }
    }
    assert_eq!(
        seen, 18,
        "the sample set changed: update this count and the README"
    );
}
