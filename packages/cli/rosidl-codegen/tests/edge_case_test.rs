// Edge case tests - verify generator handles unusual but valid inputs
use rosidl_codegen::{GeneratorError, generate_message_package};
use rosidl_parser::{Field, FieldType, Message, PrimitiveType, parse_message};
use std::collections::BTreeSet;

#[test]
fn test_empty_message() -> Result<(), GeneratorError> {
    let msg_def = "";
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "Empty", &msg, &BTreeSet::new())?;

    assert!(result.message_rmw.contains("Empty"));
    assert!(result.message_idiomatic.contains("Empty"));

    Ok(())
}

#[test]
fn test_message_with_only_constants() -> Result<(), GeneratorError> {
    let msg_def = r#"int32 MAX_VALUE=100
int32 MIN_VALUE=0
string DEFAULT_NAME="test"
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "Constants", &msg, &BTreeSet::new())?;

    assert!(result.message_rmw.contains("MAX_VALUE"));
    assert!(result.message_rmw.contains("MIN_VALUE"));
    assert!(result.message_rmw.contains("DEFAULT_NAME"));

    Ok(())
}

#[test]
fn test_very_large_array() -> Result<(), GeneratorError> {
    let mut msg = Message::new();
    msg.fields.push(Field {
        field_type: FieldType::Array {
            element_type: Box::new(FieldType::Primitive(PrimitiveType::Int32)),
            size: 1000,
        },
        name: "huge_array".to_string(),
        default_value: None,
    });

    let result = generate_message_package("test_msgs", "HugeArray", &msg, &BTreeSet::new())?;

    assert!(result.message_rmw.contains("[i32; 1000]"));
    assert!(result.cargo_toml.contains("big-array"));

    Ok(())
}

/// Issue 1244 — a `[primitive; N]` field is `Copy`, so neither conversion
/// direction may call `.clone()` on it (`clippy::clone_on_copy`, denied in the
/// `generated_message_crate` compile-check fixture).
///
/// BOTH array kinds are asserted here on purpose. `PrimitiveArray` (N <= 32) is
/// covered by `rust_surface_golden` through `Shapes.arr_fixed` /
/// `Bounded.fixed`; `LargeArray` (N > 32) is covered by NOTHING else — the
/// fingerprint corpus carries no array past 32, and the compile-check fixture's
/// `ArrayMsg` stops at exactly 32. So the second half of this test is the only
/// guard on that branch, and it asserts on the emitted STRING rather than
/// compiling it because the emitter writes
/// `#[serde(with = "serde_big_array::BigArray")]` for a large array and the
/// fixture crate carries no such dependency.
#[test]
fn copy_arrays_are_not_cloned_in_either_direction() -> Result<(), GeneratorError> {
    let msg_def = r#"int32[5] small_array
int32[40] large_array
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "CopyArrays", &msg, &BTreeSet::new())?;

    for field in ["small_array", "large_array"] {
        for owner in ["idiomatic", "rmw"] {
            let cloned = format!("{owner}.{field}.clone()");
            assert!(
                !result.message_idiomatic.contains(&cloned),
                "emitted `{cloned}` — `[i32; N]` is `Copy` for every N, so this is \
                 `clippy::clone_on_copy` (issue 1244)"
            );
        }
        // The copy itself must still be emitted, so the assertions above cannot
        // pass by the field having dropped out of the conversion entirely.
        assert!(
            result
                .message_idiomatic
                .contains(&format!("{field}: idiomatic.{field},")),
            "no idiomatic -> rmw copy for `{field}`"
        );
        assert!(
            result
                .message_idiomatic
                .contains(&format!("{field}: rmw.{field},")),
            "no rmw -> idiomatic copy for `{field}`"
        );
    }

    Ok(())
}

#[test]
fn test_all_primitive_types() -> Result<(), GeneratorError> {
    let msg_def = r#"bool bool_field
byte byte_field
char char_field
int8 int8_field
uint8 uint8_field
int16 int16_field
uint16 uint16_field
int32 int32_field
uint32 uint32_field
int64 int64_field
uint64 uint64_field
float32 float32_field
float64 float64_field
string string_field
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "AllPrimitives", &msg, &BTreeSet::new())?;

    // Verify all Rust primitive types are present
    assert!(result.message_rmw.contains("bool"));
    assert!(result.message_rmw.contains("i8"));
    assert!(result.message_rmw.contains("u8"));
    assert!(result.message_rmw.contains("i16"));
    assert!(result.message_rmw.contains("u16"));
    assert!(result.message_rmw.contains("i32"));
    assert!(result.message_rmw.contains("u32"));
    assert!(result.message_rmw.contains("i64"));
    assert!(result.message_rmw.contains("u64"));
    assert!(result.message_rmw.contains("f32"));
    assert!(result.message_rmw.contains("f64"));
    assert!(result.message_rmw.contains("String") || result.message_rmw.contains("string"));

    Ok(())
}

#[test]
fn test_all_array_variants() -> Result<(), GeneratorError> {
    let msg_def = r#"int32[5] fixed_array
int32[] unbounded_sequence
int32[<=10] bounded_sequence
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "ArrayVariants", &msg, &BTreeSet::new())?;

    // Verify different array types in RMW layer
    assert!(result.message_rmw.contains("[i32; 5]"));
    assert!(result.message_rmw.contains("Sequence<i32>"));
    assert!(result.message_rmw.contains("BoundedSequence<i32, 10>"));

    // Verify idiomatic layer uses Vec for sequences
    assert!(result.message_idiomatic.contains("Vec<i32>"));

    Ok(())
}

#[test]
fn test_all_string_variants() -> Result<(), GeneratorError> {
    let msg_def = r#"string unbounded_string
string<=256 bounded_string
wstring unbounded_wstring
wstring<=128 bounded_wstring
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "StringVariants", &msg, &BTreeSet::new())?;

    // RMW layer should have rosidl types
    assert!(
        result.message_rmw.contains("rosidl_runtime_rs::String")
            || result.message_rmw.contains("BoundedString")
    );

    // Idiomatic layer should use std::string::String
    assert!(result.message_idiomatic.contains("std::string::String"));

    Ok(())
}

#[test]
fn test_deeply_nested_message() -> Result<(), GeneratorError> {
    let msg_def = r#"geometry_msgs/PoseStamped pose
geometry_msgs/TwistStamped twist
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("nav_msgs", "Odometry", &msg, &BTreeSet::new())?;

    // Should handle namespaced types
    assert!(result.message_rmw.contains("geometry_msgs"));
    assert!(result.cargo_toml.contains("geometry_msgs"));

    Ok(())
}

#[test]
fn test_message_with_unicode_comment() -> Result<(), GeneratorError> {
    // Note: ROS IDL doesn't officially support Unicode in identifiers,
    // but comments should be fine
    let msg_def = r#"# This message contains Unicode: 你好世界 🚀
int32 x
float64 y  # Position données en mètres
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "Unicode", &msg, &BTreeSet::new())?;

    // Should generate successfully even with Unicode in comments
    assert!(result.message_rmw.contains("Unicode"));
    assert!(result.message_rmw.contains("pub x: i32"));
    assert!(result.message_rmw.contains("pub y: f64"));

    Ok(())
}

#[test]
fn test_unusual_field_names() -> Result<(), GeneratorError> {
    // Field names that might conflict with Rust keywords are escaped
    let msg_def = r#"int32 type
int32 match
int32 async
int32 normal_field
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "Keywords", &msg, &BTreeSet::new())?;

    // Keywords should be escaped with underscore
    assert!(result.message_rmw.contains("type_"));
    assert!(result.message_rmw.contains("match_"));
    assert!(result.message_rmw.contains("async_"));
    assert!(result.message_rmw.contains("normal_field"));

    Ok(())
}

/// GitHub #7082: the C and C++ headers spell a field as rosidl does, escaping
/// only a C++ keyword. `visualization_msgs/msg/Marker` has a field `type`,
/// which is a Rust keyword and not a C++ one, so upstream code writes
/// `marker.type = Marker::ARROW;`. The Rust surface keeps `type_`.
#[test]
fn c_and_cpp_headers_escape_only_cpp_keywords() {
    let msg = parse_message("int32 type\nint32 match\nint32 class\nint32 ref\n").unwrap();
    let resolver = rosidl_codegen::CapacityResolver::empty();

    let cpp = rosidl_codegen::generate_cpp_message_package(
        "visualization_msgs",
        "Marker",
        &msg,
        "h",
        &resolver,
    )
    .unwrap();
    for spelled in [" type = {};", " match = {};", " class_ = {};", " ref = {};"] {
        assert!(
            cpp.header.contains(spelled),
            "C++ header lacks `{spelled}`:\n{}",
            cpp.header
        );
    }
    for wrong in [" type_ = {};", " match_ = {};", " ref_ = {};"] {
        assert!(
            !cpp.header.contains(wrong),
            "C++ header renames a non-keyword: `{wrong}`"
        );
    }

    let c = rosidl_codegen::generate_c_message_package(
        "visualization_msgs",
        "Marker",
        &msg,
        "h",
        &resolver,
    )
    .unwrap();
    for spelled in [" type;", " match;", " class_;", " ref;"] {
        assert!(
            c.header.contains(spelled),
            "C header lacks `{spelled}`:\n{}",
            c.header
        );
    }

    // The Rust FFI mirror of the C++ struct keeps Rust's escape.
    assert!(
        cpp.ffi.types_rs.contains("pub type_:"),
        "{}",
        cpp.ffi.types_rs
    );
}

#[test]
fn test_field_names_with_numbers() -> Result<(), GeneratorError> {
    let msg_def = r#"int32 field1
int32 field2
int32 field10
int32 field100
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "Numbered", &msg, &BTreeSet::new())?;

    assert!(result.message_rmw.contains("field1"));
    assert!(result.message_rmw.contains("field2"));
    assert!(result.message_rmw.contains("field10"));
    assert!(result.message_rmw.contains("field100"));

    Ok(())
}

#[test]
fn test_mixed_case_field_names() -> Result<(), GeneratorError> {
    // ROS typically uses snake_case, but test mixed cases
    let msg_def = r#"int32 snake_case_field
int32 camelCaseField
int32 PascalCaseField
int32 UPPER_CASE_FIELD
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "MixedCase", &msg, &BTreeSet::new())?;

    // All field names should be preserved as-is (not converted)
    assert!(result.message_rmw.contains("snake_case_field"));
    // Note: These may be escaped or modified, but should generate without error

    Ok(())
}

#[test]
fn test_array_of_arrays() -> Result<(), GeneratorError> {
    let msg_def = r#"int32[5][10] matrix
"#;

    // Issue 0702 — this used to accept all THREE outcomes (parses and generates,
    // parses and fails to generate, does not parse), printing whichever
    // happened. A test that welcomes every result asserts nothing: it would have
    // stayed green if the parser started accepting `int32[5][10]` and emitted
    // nonsense, and equally if it began panicking on a shape ROS 2 does not have.
    //
    // Measured behaviour today: the parser REJECTS it. ROS 2 IDL has no
    // multi-dimensional array type, so rejecting is correct, and that is the
    // fact worth pinning. If this ever starts parsing, that is a real change in
    // what the parser accepts and this test should be REWRITTEN to say what the
    // generator must then do — not relaxed back into accepting anything.
    let parsed = parse_message(msg_def);
    assert!(
        parsed.is_err(),
        "`int32[5][10]` parsed, but ROS 2 IDL has no multi-dimensional arrays. \
         If the parser now accepts this deliberately, decide what \
         `generate_message_package` must emit and assert THAT."
    );

    Ok(())
}

#[test]
fn test_maximum_field_count() -> Result<(), GeneratorError> {
    // Test a message with many fields (stress test)
    let mut fields = Vec::new();
    for i in 0..100 {
        fields.push(format!("int32 field{}", i));
    }
    let msg_def = fields.join("\n");

    let msg = parse_message(&msg_def).unwrap();

    let result = generate_message_package("test_msgs", "ManyFields", &msg, &BTreeSet::new())?;

    // Should handle 100+ fields without issue
    assert!(result.message_rmw.contains("field0"));
    assert!(result.message_rmw.contains("field99"));

    Ok(())
}

#[test]
fn test_long_field_name() -> Result<(), GeneratorError> {
    let long_name = "a".repeat(200);
    let msg_def = format!("int32 {}\n", long_name);

    let msg = parse_message(&msg_def).unwrap();

    let result = generate_message_package("test_msgs", "LongName", &msg, &BTreeSet::new())?;

    // Should handle very long field names
    assert!(result.message_rmw.contains(&long_name));

    Ok(())
}

#[test]
fn test_constants_with_special_values() -> Result<(), GeneratorError> {
    // Test simpler constants (avoid negative values and reserved words as constant names)
    let msg_def = r#"int32 ZERO=0
int32 HUNDRED=100
int32 MAX_VALUE=2147483647
float64 PI=3.14159
bool ENABLED=true
bool DISABLED=false
"#;
    let msg = parse_message(msg_def).unwrap();

    let result = generate_message_package("test_msgs", "SpecialConstants", &msg, &BTreeSet::new())?;

    assert!(result.message_rmw.contains("ZERO"));
    assert!(result.message_rmw.contains("HUNDRED"));
    assert!(result.message_rmw.contains("MAX_VALUE"));
    assert!(result.message_rmw.contains("PI"));
    assert!(result.message_rmw.contains("ENABLED"));
    assert!(result.message_rmw.contains("DISABLED"));

    Ok(())
}

/// phase-488 — a message that NESTS an empty one (Nav2's
/// `nav2_msgs/srv/ClearEntireCostmap`, a `std_msgs/Empty` field) calls the
/// nested type's field serializers, so the C++ pack's TYPES half must emit them
/// for an empty message too. It emitted none, and the nesting package's FFI
/// crate failed with `cannot find function serialize_std_msgs_msg_empty_fields`.
/// They carry rosidl's one padding member (issue 1293), as the C and Rust
/// packs' nested serializers already do.
#[test]
fn an_empty_message_has_the_field_serializers_a_nesting_message_calls() {
    let msg = parse_message("").unwrap();
    let resolver = rosidl_codegen::CapacityResolver::empty();
    let pkg =
        rosidl_codegen::generate_cpp_message_package("std_msgs", "Empty", &msg, "h", &resolver)
            .unwrap();
    let types = &pkg.ffi.types_rs;
    assert!(
        types.contains("pub fn serialize_std_msgs_msg_empty_fields("),
        "no field serializer for an empty message:\n{types}"
    );
    assert!(
        types.contains("pub fn deserialize_std_msgs_msg_empty_fields("),
        "no field deserializer for an empty message:\n{types}"
    );
    assert!(
        types.contains("writer.write_u8(0)?;"),
        "the padding member is not written"
    );
    assert!(
        types.contains("out._dummy = reader.read_u8()?;"),
        "the padding member is not read"
    );
}

/// Issue 2215 — a message whose first field is a `builtin_interfaces/Time`
/// (or a `Header`) states `STAMP_OFFSET` in its C++ header, the same offset
/// the Rust pack states as `RosMessage::STAMP_OFFSET`, so a C++ subscription
/// can feed its topic's contracted age row; a message without one states none.
#[test]
fn a_stamped_message_states_its_stamp_offset_in_the_cpp_header() {
    let resolver = rosidl_codegen::CapacityResolver::empty();
    let stamped = parse_message("builtin_interfaces/Time stamp\nbool autonomous\n").unwrap();
    let pkg = rosidl_codegen::generate_cpp_message_package(
        "tier4_system_msgs",
        "OperationModeAvailability",
        &stamped,
        "h",
        &resolver,
    )
    .unwrap();
    assert!(
        pkg.header
            .contains("static constexpr uint16_t STAMP_OFFSET = 4;"),
        "no STAMP_OFFSET in:\n{}",
        pkg.header
    );
    let plain = parse_message("bool autonomous\n").unwrap();
    let pkg =
        rosidl_codegen::generate_cpp_message_package("x_msgs", "Plain", &plain, "h", &resolver)
            .unwrap();
    assert!(!pkg.header.contains("STAMP_OFFSET"), "{}", pkg.header);
}
