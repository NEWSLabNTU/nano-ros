mod action;
pub(crate) mod common;
pub mod cpp;
mod msg;
pub mod naming;
mod srv;

pub use action::{
    GeneratedActionPackage, GeneratedCActionPackage, GeneratedNrosActionPackage,
    generate_action_package, generate_c_action_package, generate_nros_action_package,
    generate_nros_inline_action,
};
pub use common::GeneratorError;
pub use cpp::{
    GeneratedCppActionPackage, GeneratedCppPackage, GeneratedCppServicePackage, GeneratedFfiRs,
    generate_cpp_action_package, generate_cpp_message_package,
    generate_cpp_message_package_with_lookup, generate_cpp_service_package,
};
pub use msg::{
    GeneratedCPackage, GeneratedNrosPackage, GeneratedPackage, generate_c_message_package,
    generate_c_message_package_with_lookup, generate_message_package, generate_nros_inline_message,
    generate_nros_message_package,
};
pub use srv::{
    GeneratedCServicePackage, GeneratedNrosServicePackage, GeneratedServicePackage,
    generate_c_service_package, generate_nros_inline_service, generate_nros_service_package,
    generate_service_package,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::RosEdition;
    use rosidl_parser::{
        Field, FieldType, PrimitiveType, parse_action, parse_message, parse_service,
    };
    use std::collections::BTreeSet;

    #[test]
    fn test_simple_message_generation() {
        let msg = parse_message("int32 x\nfloat64 y\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_message_package("test_msgs", "Point", &msg, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("test_msgs"));
        assert!(pkg.message_rmw.contains("i32"));
        assert!(pkg.message_rmw.contains("f64"));
    }

    #[test]
    fn test_message_with_dependencies() {
        let msg = parse_message("geometry_msgs/Point position\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_message_package("nav_msgs", "Odometry", &msg, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("geometry_msgs"));
    }

    #[test]
    fn test_message_with_large_array() {
        let mut msg = rosidl_parser::Message::new();
        msg.fields.push(Field {
            field_type: FieldType::Array {
                element_type: Box::new(FieldType::Primitive(PrimitiveType::Int32)),
                size: 64,
            },
            name: "data".to_string(),
            default_value: None,
        });

        let deps = BTreeSet::new();
        let result = generate_message_package("test_msgs", "LargeArray", &msg, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("big-array"));
    }

    #[test]
    fn test_message_with_keyword_field() {
        let msg = parse_message("int32 type\nfloat64 match\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_message_package("test_msgs", "Keywords", &msg, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.message_rmw.contains("type_"));
        assert!(pkg.message_rmw.contains("match_"));
    }

    #[test]
    fn test_simple_service_generation() {
        let srv = parse_service("int32 a\nint32 b\n---\nint32 sum\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_service_package("example_interfaces", "AddTwoInts", &srv, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("example_interfaces"));
        assert!(pkg.lib_rs.contains("pub mod srv"));
        assert!(pkg.service_rmw.contains("AddTwoIntsRequest"));
        assert!(pkg.service_rmw.contains("AddTwoIntsResponse"));
        assert!(pkg.service_idiomatic.contains("AddTwoIntsRequest"));
        assert!(pkg.service_idiomatic.contains("AddTwoIntsResponse"));
    }

    #[test]
    fn test_service_with_dependencies() {
        let srv = parse_service("geometry_msgs/Point position\n---\nbool success\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_service_package("test_srvs", "CheckPoint", &srv, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("geometry_msgs"));
    }

    #[test]
    fn test_simple_action_generation() {
        let action =
            parse_action("int32 order\n---\nint32[] sequence\n---\nint32[] partial_sequence\n")
                .unwrap();
        let deps = BTreeSet::new();

        let result = generate_action_package("example_interfaces", "Fibonacci", &action, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("example_interfaces"));
        assert!(pkg.lib_rs.contains("pub mod action"));
        assert!(pkg.action_rmw.contains("FibonacciGoal"));
        assert!(pkg.action_rmw.contains("FibonacciResult"));
        assert!(pkg.action_rmw.contains("FibonacciFeedback"));
        assert!(pkg.action_idiomatic.contains("FibonacciGoal"));
        assert!(pkg.action_idiomatic.contains("FibonacciResult"));
        assert!(pkg.action_idiomatic.contains("FibonacciFeedback"));
    }

    #[test]
    fn test_action_with_dependencies() {
        let action = parse_action(
            "geometry_msgs/Point target\n---\nfloat64 distance\n---\nfloat64 current_distance\n",
        )
        .unwrap();
        let deps = BTreeSet::new();

        let result = generate_action_package("test_actions", "Navigate", &action, &deps);
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.cargo_toml.contains("geometry_msgs"));
    }

    // ========================================================================
    // nros Backend Tests
    // ========================================================================

    #[test]
    fn test_nros_simple_message_generation() {
        let msg = parse_message("int32 x\nfloat64 y\nstring name\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_nros_message_package(
            "test_msgs",
            "Point",
            &msg,
            &deps,
            "0.1.0",
            RosEdition::Humble.type_hash(),
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Check Cargo.toml has nros dependencies
        assert!(pkg.cargo_toml.contains("nros-core"));
        assert!(pkg.cargo_toml.contains("nros-serdes"));
        assert!(pkg.cargo_toml.contains("heapless"));

        // Check lib.rs is no_std
        assert!(pkg.lib_rs.contains("#![no_std]"));
        assert!(pkg.lib_rs.contains("pub mod msg"));

        // Check message contains proper types
        assert!(pkg.message_rs.contains("pub x: i32"));
        assert!(pkg.message_rs.contains("pub y: f64"));
        assert!(pkg.message_rs.contains("heapless::String<256>"));

        // Check it has Serialize/Deserialize implementations
        assert!(pkg.message_rs.contains("impl Serialize for Point"));
        assert!(pkg.message_rs.contains("impl Deserialize for Point"));
        assert!(pkg.message_rs.contains("impl RosMessage for Point"));
    }

    #[test]
    fn test_nros_message_with_sequence() {
        let msg = parse_message("int32[] data\n").unwrap();
        let deps = BTreeSet::new();

        let result = generate_nros_message_package(
            "test_msgs",
            "IntArray",
            &msg,
            &deps,
            "0.1.0",
            RosEdition::Humble.type_hash(),
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();
        // Check sequence uses heapless::Vec
        assert!(pkg.message_rs.contains("heapless::Vec<i32"));
    }

    #[test]
    fn test_nros_service_generation() {
        let srv = parse_service("int64 a\nint64 b\n---\nint64 sum\n").unwrap();
        let deps = BTreeSet::new();

        let ph = RosEdition::Humble.type_hash();
        let result = generate_nros_service_package(
            "test_srvs",
            "AddTwoInts",
            &srv,
            &deps,
            "0.1.0",
            ph,
            ph,
            ph,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Check Cargo.toml
        assert!(pkg.cargo_toml.contains("nros-core"));

        // Check lib.rs
        assert!(pkg.lib_rs.contains("pub mod srv"));

        // Check service types
        assert!(pkg.service_rs.contains("AddTwoIntsRequest"));
        assert!(pkg.service_rs.contains("AddTwoIntsResponse"));
        assert!(pkg.service_rs.contains("pub a: i64"));
        assert!(pkg.service_rs.contains("pub b: i64"));
        assert!(pkg.service_rs.contains("pub sum: i64"));

        // Check RosService impl
        assert!(pkg.service_rs.contains("impl RosService for AddTwoInts"));

        // K.7.1.c: nros_serdes::Message impl on both halves with the
        // rosidl `<pkg>/srv/<Svc>_Request|Response` TYPE_NAME convention.
        assert!(
            pkg.service_rs
                .contains("impl ::nros_serdes::Message for AddTwoIntsRequest")
        );
        assert!(
            pkg.service_rs
                .contains("impl ::nros_serdes::Message for AddTwoIntsResponse")
        );
        assert!(
            pkg.service_rs
                .contains("\"test_srvs/srv/AddTwoInts_Request\"")
        );
        assert!(
            pkg.service_rs
                .contains("\"test_srvs/srv/AddTwoInts_Response\"")
        );
    }

    #[test]
    fn test_nros_action_generation() {
        let action =
            parse_action("int32 order\n---\nint32[] sequence\n---\nint32[] partial_sequence\n")
                .unwrap();
        let deps = BTreeSet::new();

        let hashes = crate::rihs::ActionTypeHashes::uniform(RosEdition::Humble.type_hash());
        let result = generate_nros_action_package(
            "example_interfaces",
            "Fibonacci",
            &action,
            &deps,
            "0.1.0",
            &hashes,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Check Cargo.toml
        assert!(pkg.cargo_toml.contains("nros-core"));

        // Check lib.rs
        assert!(pkg.lib_rs.contains("pub mod action"));

        // Check action types
        assert!(pkg.action_rs.contains("FibonacciGoal"));
        assert!(pkg.action_rs.contains("FibonacciResult"));
        assert!(pkg.action_rs.contains("FibonacciFeedback"));
        assert!(pkg.action_rs.contains("pub order: i32"));

        // Check RosAction impl
        assert!(pkg.action_rs.contains("impl RosAction for Fibonacci"));
        assert!(pkg.action_rs.contains("type Goal = FibonacciGoal"));
        assert!(pkg.action_rs.contains("type Result = FibonacciResult"));
        assert!(pkg.action_rs.contains("type Feedback = FibonacciFeedback"));

        // K.7.1.c: nros_serdes::Message impl on all three halves with
        // the rosidl `<pkg>/action/<Action>_<Half>` TYPE_NAME convention.
        assert!(
            pkg.action_rs
                .contains("impl ::nros_serdes::Message for FibonacciGoal")
        );
        assert!(
            pkg.action_rs
                .contains("impl ::nros_serdes::Message for FibonacciResult")
        );
        assert!(
            pkg.action_rs
                .contains("impl ::nros_serdes::Message for FibonacciFeedback")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_Goal\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_Result\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_Feedback\"")
        );
        // Sequence-of-int32 for Result + Feedback emits prefixed FT_ idents
        // to avoid module-scope collisions.
        assert!(pkg.action_rs.contains("RESULT_FT_SEQUENCE_ELEM"));
        assert!(pkg.action_rs.contains("FEEDBACK_FT_PARTIAL_SEQUENCE_ELEM"));

        // ----------------------------------------------------------------
        // K.7.1.d — five rosidl envelope structs each with
        // Serialize / Deserialize / RosMessage / ::nros_serdes::Message.
        // ----------------------------------------------------------------
        for envelope in &[
            "Fibonacci_SendGoal_Request",
            "Fibonacci_SendGoal_Response",
            "Fibonacci_GetResult_Request",
            "Fibonacci_GetResult_Response",
            "Fibonacci_FeedbackMessage",
        ] {
            assert!(
                pkg.action_rs.contains(&format!("pub struct {}", envelope)),
                "missing struct {}",
                envelope
            );
            assert!(
                pkg.action_rs
                    .contains(&format!("impl Serialize for {}", envelope)),
                "missing Serialize for {}",
                envelope
            );
            assert!(
                pkg.action_rs
                    .contains(&format!("impl Deserialize for {}", envelope)),
                "missing Deserialize for {}",
                envelope
            );
            assert!(
                pkg.action_rs
                    .contains(&format!("impl RosMessage for {}", envelope)),
                "missing RosMessage for {}",
                envelope
            );
            assert!(
                pkg.action_rs
                    .contains(&format!("impl ::nros_serdes::Message for {}", envelope)),
                "missing nros_serdes::Message for {}",
                envelope
            );
        }
        // Envelope field layout: goal_id is the nested UUID, NOT a flat [u8;16].
        assert!(
            pkg.action_rs
                .contains("pub goal_id: unique_identifier_msgs::msg::UUID")
        );
        assert!(pkg.action_rs.contains("pub goal: FibonacciGoal"));
        assert!(pkg.action_rs.contains("pub accepted: bool"));
        assert!(
            pkg.action_rs
                .contains("pub stamp: builtin_interfaces::msg::Time")
        );
        assert!(pkg.action_rs.contains("pub status: i8"));
        assert!(pkg.action_rs.contains("pub result: FibonacciResult"));
        assert!(pkg.action_rs.contains("pub feedback: FibonacciFeedback"));
        // ROS-form Message::TYPE_NAME on each envelope.
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_SendGoal_Request\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_SendGoal_Response\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_GetResult_Request\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_GetResult_Response\"")
        );
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces/action/Fibonacci_FeedbackMessage\"")
        );
        // DDS-mangled RosMessage::TYPE_NAME (one spot-check).
        assert!(
            pkg.action_rs
                .contains("\"example_interfaces::action::dds_::Fibonacci_SendGoal_Request_\"")
        );
        // K.7.1.d: action Cargo.toml depends on unique_identifier_msgs
        // + builtin_interfaces for the envelope nested types.
        assert!(pkg.cargo_toml.contains("unique_identifier_msgs"));
        assert!(pkg.cargo_toml.contains("builtin_interfaces"));

        // ----------------------------------------------------------------
        // K.7.1.d.b — RosAction impl binds each of the five envelope
        // structs as an associated type so generic
        // `register_type::<A::SendGoalRequest>()` calls in nano-ros's
        // runtime can name them without knowing the action's concrete
        // module path.
        // ----------------------------------------------------------------
        assert!(
            pkg.action_rs
                .contains("type SendGoalRequest = Fibonacci_SendGoal_Request"),
            "missing associated type SendGoalRequest"
        );
        assert!(
            pkg.action_rs
                .contains("type SendGoalResponse = Fibonacci_SendGoal_Response"),
            "missing associated type SendGoalResponse"
        );
        assert!(
            pkg.action_rs
                .contains("type GetResultRequest = Fibonacci_GetResult_Request"),
            "missing associated type GetResultRequest"
        );
        assert!(
            pkg.action_rs
                .contains("type GetResultResponse = Fibonacci_GetResult_Response"),
            "missing associated type GetResultResponse"
        );
        assert!(
            pkg.action_rs
                .contains("type FeedbackMessage = Fibonacci_FeedbackMessage"),
            "missing associated type FeedbackMessage"
        );
    }

    // ========================================================================
    // C Code Generation Tests
    // ========================================================================

    #[test]
    fn test_c_simple_message_generation() {
        let msg = parse_message("int32 x\nfloat64 y\nbool flag\n").unwrap();
        let pkg = generate_c_message_package(
            "test_msgs",
            "Point",
            &msg,
            "abc123",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();

        // rosidl's names (phase-492 W7).
        assert!(pkg.header.contains("#ifndef TEST_MSGS__MSG__POINT_H_"));
        assert!(
            pkg.header
                .contains("typedef struct test_msgs__msg__Point {")
        );
        assert!(pkg.header.contains("int32_t x"));
        assert!(pkg.header.contains("double y"));
        assert!(pkg.header.contains("bool flag"));
        assert!(pkg.header.contains("test_msgs__msg__Point__init_in("));
        assert!(pkg.header.contains("test_msgs__msg__Point__serialize("));
        assert!(pkg.header.contains("test_msgs__msg__Point__deserialize("));
        assert!(
            pkg.header
                .contains("extern const rclc_message_type_t test_msgs__msg__Point__nros_type;")
        );
        // rosidl's allocating init is refused, naming the alternative.
        assert!(pkg.header.contains(
            "#define test_msgs__msg__Point__init(...) rosidl_allocates__use__test_msgs__msg__Point__init_in"
        ));

        assert!(pkg.source.contains("#include \"test_msgs/msg/point.h\""));
        assert!(pkg.source.contains("rclc_cdr_write_i32"));
        assert!(pkg.source.contains("rclc_cdr_write_f64"));
        assert!(pkg.source.contains("rclc_cdr_write_bool"));
        assert!(
            pkg.source
                .contains(".serialize = test_msgs__msg__Point__nros_serialize_erased")
        );

        assert_eq!(pkg.header_name, "point.h");
        assert_eq!(pkg.source_name, "point.c");
    }

    /// Emit the generated borrowed C header+source to `tmp/borrowed_e2e/` for
    /// the host compile-and-run E2E (235.4). `#[ignore]` — run explicitly:
    ///   cargo test -p rosidl-codegen emit_c_borrowed_e2e -- --ignored
    #[test]
    #[ignore = "emits files for the host C E2E driver"]
    fn emit_c_borrowed_e2e() {
        let msg =
            parse_message("uint32 width\nstring label\nuint8[] data\nfloat32[] ranges\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "e2e_msgs/Borrowed.label"  = { cap = 64,  mode = "view" }
            "e2e_msgs/Borrowed.data"   = { cap = 256, mode = "view" }
            "e2e_msgs/Borrowed.ranges" = { cap = 256, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("e2e_msgs", "Borrowed", &msg, "h", &resolver).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .join("tmp/borrowed_e2e/e2e_msgs/msg");
        // phase-492 W7 — rosidl's layout, so the driver includes
        // `<e2e_msgs/msg/borrowed.h>` with `tmp/borrowed_e2e` on the path.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&pkg.header_name), &pkg.header).unwrap();
        std::fs::write(dir.join(&pkg.source_name), &pkg.source).unwrap();
        eprintln!(
            "emitted {} + {} to {}",
            pkg.header_name,
            pkg.source_name,
            dir.display()
        );
    }

    /// Emit the generated borrowed C++ header + Rust FFI glue to
    /// `tmp/borrowed_cpp_e2e/` for the host C++ E2E (235.8). `#[ignore]`:
    ///   cargo test -p rosidl-codegen emit_cpp_borrowed_e2e -- --ignored
    #[test]
    #[ignore = "emits files for the host C++ E2E driver"]
    fn emit_cpp_borrowed_e2e() {
        let msg =
            parse_message("uint32 width\nstring label\nuint8[] data\nfloat32[] ranges\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "e2e_msgs/Borrowed.label"  = { cap = 64,  mode = "view" }
            "e2e_msgs/Borrowed.data"   = { cap = 256, mode = "view" }
            "e2e_msgs/Borrowed.ranges" = { cap = 256, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg =
            generate_cpp_message_package("e2e_msgs", "Borrowed", &msg, "h", &resolver).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .join("tmp/borrowed_cpp_e2e");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&pkg.header_name), &pkg.header).unwrap();
        std::fs::write(dir.join(&pkg.ffi.types_rs_name), &pkg.ffi.types_rs).unwrap();
        std::fs::write(dir.join(&pkg.ffi.exports_rs_name), &pkg.ffi.exports_rs).unwrap();
        eprintln!(
            "emitted {} + {} + {} to {}",
            pkg.header_name,
            pkg.ffi.types_rs_name,
            pkg.ffi.exports_rs_name,
            dir.display()
        );
    }

    #[test]
    fn test_c_borrowed_view_generation() {
        // RFC-0033 `view` (Phase 235): a `mode = "view"` field emits a
        // `{Msg}_View` (borrowed field as an `rclc/detail/view.h` view, copied
        // fields owned) + `{Msg}_deserialize_view`, alongside the unchanged
        // owned struct.
        let msg = parse_message("uint32 width\nstring encoding\nuint8[] data\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Image.data" = { cap = 921600, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("test_msgs", "Image", &msg, "h", &resolver).unwrap();
        let h = &pkg.header;
        let c = &pkg.source;

        // Owned struct + the borrowed.h include + the view + the decl.
        assert!(
            h.contains("typedef struct test_msgs__msg__Image {"),
            "owned struct missing:\n{h}"
        );
        assert!(
            h.contains("#include <rclc/detail/view.h>"),
            "borrowed include missing:\n{h}"
        );
        assert!(
            h.contains("typedef struct test_msgs__msg__Image__View {"),
            "view missing:\n{h}"
        );
        assert!(
            h.contains("rclc_view_bytes_t data;"),
            "borrowed byte view missing:\n{h}"
        );
        // Copied field stays owned in the view. (C headers stay plain —
        // the 0256 value-init applies to the C++ templates only.)
        assert!(
            h.contains("uint32_t width;"),
            "owned scalar missing from view:\n{h}"
        );
        assert!(
            h.contains("int32_t test_msgs__msg__Image__deserialize_view("),
            "borrowed deserialize decl missing:\n{h}"
        );

        // Source: the borrowed field is read with the zero-copy borrow helper.
        assert!(
            c.contains("rclc_cdr_borrow_bytes(&ptr, end, origin, &out->data)"),
            "borrow call missing:\n{c}"
        );
    }

    #[test]
    fn test_c_borrowed_string_and_float_views() {
        // string → rclc_view_str_t / borrow_string; float32[] → the
        // alignment-agnostic LE view / borrow_le_slice_f32.
        let msg = parse_message("string label\nfloat32[] ranges\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Scan.label" = { cap = 256, mode = "view" }
            "test_msgs/Scan.ranges" = { cap = 4096, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("test_msgs", "Scan", &msg, "h", &resolver).unwrap();
        let h = &pkg.header;
        let c = &pkg.source;
        assert!(
            h.contains("rclc_view_str_t label;"),
            "borrowed str view missing:\n{h}"
        );
        assert!(
            h.contains("rclc_le_slice_view_f32_t ranges;"),
            "LE f32 view missing:\n{h}"
        );
        assert!(
            c.contains("rclc_cdr_borrow_string(&ptr, end, origin, &out->label)"),
            "{c}"
        );
        assert!(
            c.contains("rclc_cdr_borrow_le_slice_f32(&ptr, end, origin, &out->ranges)"),
            "{c}"
        );
    }

    #[test]
    fn test_c_borrowed_rejects_string_sequence() {
        // Sequence-of-string has no flat byte span → rejected (same as Rust).
        let msg = parse_message("string[] names\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Names.names" = { cap = 16, mode = "view" }
            "#,
        )
        .unwrap();
        let err = generate_c_message_package("test_msgs", "Names", &msg, "h", &resolver);
        assert!(
            err.is_err(),
            "expected borrowed string-sequence to be rejected"
        );
    }

    #[test]
    fn test_cpp_borrowed_view_generation() {
        // RFC-0033 borrowed (Phase 235, issue 0021): C++ borrowed emits {Msg}View
        // (Span/StringView/LeSpan) + deserialize_view wrapping a Rust FFI
        // offset seam; the owned {Msg} struct + repr are unchanged.
        let msg = parse_message("uint32 width\nstring encoding\nuint8[] data\nfloat32[] ranges\n")
            .unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Image.data" = { cap = 921600, mode = "view" }
            "test_msgs/Image.ranges" = { cap = 4096, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("test_msgs", "Image", &msg, "h", &resolver).unwrap();
        let h = &pkg.header;
        let rs = &pkg.ffi.combined();

        // Header: span include, view struct, view field types, wrapper + extern.
        assert!(
            h.contains("#include \"rclcpp/span.hpp\""),
            "span include missing:\n{h}"
        );
        assert!(
            h.contains("struct ImageView {"),
            "view struct missing:\n{h}"
        );
        assert!(
            h.contains("rclcpp::Span<uint8_t> data;"),
            "byte span missing:\n{h}"
        );
        assert!(
            h.contains("rclcpp::LeSpan<float> ranges;"),
            "LE span missing:\n{h}"
        );
        assert!(
            // issue 0256 — generated fields carry value-init (`= {}`) so
            // default-constructed messages never leak stack garbage.
            h.contains("uint32_t width = {};"),
            "owned scalar missing from view:\n{h}"
        );
        assert!(
            h.contains(
                "static int deserialize_view(const uint8_t* data, size_t len, ImageView* out)"
            ),
            "view wrapper missing:\n{h}"
        );

        // FFI: borrow struct, view repr, borrowed deserializer reads slices/le.
        assert!(
            rs.contains("pub struct nros_cpp_borrow_t"),
            "borrow_t missing:\n{rs}"
        );
        assert!(
            rs.contains("reader.read_slice_u8()?"),
            "byte borrow missing:\n{rs}"
        );
        assert!(
            rs.contains("reader.read_le_slice::<f32>()?"),
            "le borrow missing:\n{rs}"
        );
        assert!(
            rs.contains(".as_bytes().as_ptr()"),
            "le ptr extraction missing:\n{rs}"
        );
    }

    #[test]
    fn test_cpp_borrowed_string_view() {
        let msg = parse_message("string label\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Tag.label" = { cap = 256, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("test_msgs", "Tag", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.header.contains("rclcpp::StringView label;"),
            "{}",
            pkg.header
        );
        assert!(
            pkg.ffi.types_rs.contains("reader.read_string()?"),
            "{}",
            pkg.ffi.types_rs
        );
    }

    #[test]
    fn test_cpp_borrowed_rejects_nested_sequence() {
        let msg = parse_message("geometry_msgs/Point[] pts\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "test_msgs/Cloud.pts" = { cap = 16, mode = "view" }
            "#,
        )
        .unwrap();
        assert!(
            generate_cpp_message_package("test_msgs", "Cloud", &msg, "h", &resolver).is_err(),
            "expected borrowed nested-sequence to be rejected"
        );
    }

    #[test]
    fn test_cpp_no_borrowed_omits_view() {
        let msg = parse_message("uint32 x\n").unwrap();
        let pkg = generate_cpp_message_package(
            "test_msgs",
            "Plain",
            &msg,
            "h",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();
        assert!(
            !pkg.header.contains("View {"),
            "unexpected view:\n{}",
            pkg.header
        );
        assert!(
            !pkg.header.contains("rclcpp/span.hpp"),
            "unexpected span include"
        );
        assert!(
            !pkg.ffi.combined().contains("nros_cpp_borrow_t"),
            "unexpected borrow_t"
        );
    }

    #[test]
    fn test_c_no_borrowed_omits_view() {
        // Without any borrowed field, no view / include / deserialize_view.
        let msg = parse_message("uint32 x\n").unwrap();
        let pkg = generate_c_message_package(
            "test_msgs",
            "Plain",
            &msg,
            "h",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();
        assert!(
            !pkg.header.contains("_View {"),
            "unexpected view:\n{}",
            pkg.header
        );
        assert!(
            !pkg.header.contains("rclc/detail/view.h"),
            "unexpected include"
        );
        assert!(
            !pkg.source.contains("_deserialize_view"),
            "unexpected borrowed deser"
        );
    }

    #[test]
    fn test_c_message_with_string() {
        let msg = parse_message("string name\n").unwrap();
        let pkg = generate_c_message_package(
            "std_msgs",
            "String",
            &msg,
            "def456",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();
        // rosidl's member shape; the bytes live in `__Storage`.
        assert!(pkg.header.contains("rosidl_runtime_c__String name;"));
        assert!(pkg.header.contains("char name[257];"));
        assert!(pkg.source.contains("rclc_cdr_write_string_n"));
        assert!(pkg.source.contains(
            "rclc_cdr_read_string(&ptr, end, origin, msg->name.data, msg->name.capacity)"
        ));
        assert_eq!(pkg.header_name, "string.h");
    }

    #[test]
    fn test_c_message_with_array() {
        let msg = parse_message("int32[3] values\n").unwrap();
        let type_hash = "ghi789";

        let result = generate_c_message_package(
            "test_msgs",
            "IntArray",
            &msg,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();
        assert!(pkg.header.contains("int32_t values[3]"));
        assert!(pkg.source.contains("for (size_t i = 0; i < 3; ++i)"));
    }

    #[test]
    fn test_c_per_field_capacity_config() {
        // RFC-0033: big unbounded sequence + small unbounded string, one message.
        // Since phase-492 W7 the capacities size `__Storage`, not the struct.
        let msg = parse_message("uint8[] pixels\nstring label\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Frame.pixels" = 921600
            "my_msgs/Frame.label"  = 16
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("my_msgs", "Frame", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.header
                .contains("rosidl_runtime_c__uint8__Sequence pixels;"),
            "seq member missing:\n{}",
            pkg.header
        );
        assert!(
            pkg.header.contains("uint8_t pixels[921600];"),
            "seq storage cap missing:\n{}",
            pkg.header
        );
        assert!(
            pkg.header.contains("char label[17];"),
            "string storage cap missing:\n{}",
            pkg.header
        );
        assert!(!pkg.header.contains("[64]"));
    }

    #[test]
    fn test_c_borrowed_mode_supported() {
        // Phase 235 / issue 0021: C borrowed is now implemented (was rejected
        // in 229.5). A `uint8[]` borrowed field emits a byte-sequence view.
        let msg = parse_message("uint8[] data\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Blob.data" = { cap = 100, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("my_msgs", "Blob", &msg, "h", &resolver)
            .expect("C borrowed should be supported");
        assert!(
            pkg.header.contains("rclc_view_bytes_t data;"),
            "{}",
            pkg.header
        );
        assert!(
            pkg.source
                .contains("rclc_cdr_borrow_bytes(&ptr, end, origin, &out->data)"),
            "{}",
            pkg.source
        );
    }

    #[test]
    fn test_nros_borrowed_mode_view_and_marker() {
        // RFC-0033 `view` (Phase 229.6, issue 0007): a byte-sequence field
        // marked `view` additionally emits `{Msg}View<'a>` (zero-copy slice)
        // + a `{Msg}Borrow` marker, alongside the unchanged owned `{Msg}`.
        let msg = parse_message("uint32 width\nstring encoding\nuint8[] data\n").unwrap();
        let deps = BTreeSet::new();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Image.data" = { cap = 921600, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_nros_message_package(
            "my_msgs",
            "Image",
            &msg,
            &deps,
            "0.1.0",
            RosEdition::Humble.type_hash(),
            &resolver,
        )
        .unwrap();
        let rs = &pkg.message_rs;

        // Owned struct still exists for the publish path.
        assert!(
            rs.contains("pub struct Image {"),
            "owned struct missing:\n{rs}"
        );
        assert!(rs.contains("impl RosMessage for Image"), "{rs}");

        // Zero-copy view: borrowed field is a slice, copied field stays owned.
        assert!(
            rs.contains("pub struct ImageView<'a>"),
            "view missing:\n{rs}"
        );
        assert!(
            rs.contains("pub data: &'a [u8]"),
            "borrowed slice missing:\n{rs}"
        );
        assert!(
            rs.contains("impl<'a> nros_core::DeserializeView<'a> for ImageView<'a>"),
            "DeserializeView missing:\n{rs}"
        );
        assert!(
            rs.contains("reader.read_slice_u8()?"),
            "zero-copy reader missing:\n{rs}"
        );

        // Marker + ViewableMessage impl wire into create_subscription_viewable.
        assert!(
            rs.contains("pub struct ImageViewable;"),
            "marker missing:\n{rs}"
        );
        assert!(
            rs.contains("impl nros_core::ViewableMessage for ImageViewable"),
            "ViewableMessage impl missing:\n{rs}"
        );
        assert!(
            rs.contains("type View<'a> = ImageView<'a>;"),
            "GAT View missing:\n{rs}"
        );
    }

    #[test]
    fn test_nros_borrowed_float_sequence_uses_le_view() {
        // Alignment guard (229.6): a `float32[]` borrowed field becomes an
        // alignment-agnostic `LeSliceView<'a, f32>` (borrows raw LE bytes,
        // decodes per element) rather than an unaligned `&'a [f32]` cast.
        let msg = parse_message("float32[] ranges\n").unwrap();
        let deps = BTreeSet::new();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Scan.ranges" = { cap = 1080, mode = "view" }
            "#,
        )
        .unwrap();
        let pkg = generate_nros_message_package(
            "my_msgs",
            "Scan",
            &msg,
            &deps,
            "0.1.0",
            RosEdition::Humble.type_hash(),
            &resolver,
        )
        .unwrap();
        let rs = &pkg.message_rs;
        assert!(
            rs.contains("pub ranges: nros_core::LeSliceView<'a, f32>"),
            "LeSliceView field missing:\n{rs}"
        );
        assert!(
            rs.contains("reader.read_le_slice::<f32>()?"),
            "LeSliceView reader missing:\n{rs}"
        );
    }

    #[test]
    fn test_nros_borrowed_nested_sequence_errors() {
        // Sequences of nested messages / strings have no fixed-width byte span
        // and cannot borrow zero-copy — must reject with a clear error.
        let msg = parse_message("string[] tags\n").unwrap();
        let deps = BTreeSet::new();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.tags" = { cap = 16, mode = "view" }
            "#,
        )
        .unwrap();
        let err = match generate_nros_message_package(
            "my_msgs",
            "M",
            &msg,
            &deps,
            "0.1.0",
            RosEdition::Humble.type_hash(),
            &resolver,
        ) {
            Ok(_) => panic!("expected unsupported borrowed-element error"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("view"), "{err}");
        assert!(err.contains("nested"), "{err}");
    }

    #[test]
    fn test_c_heap_mode_is_a_storage_hint_and_never_allocates() {
        // phase-492 W7: RFC-0033 `heap` left the C emitter. A shared config
        // that says `heap` (for the Rust and C++ packs) still generates C, in
        // rosidl's caller-owned shape, and nothing in it allocates.
        let msg =
            parse_message("uint8[] data\nstring label\nstring[] tags\ngeometry_msgs/Point[] pts\n")
                .unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.data" = { cap = 0, mode = "heap" }
            "my_msgs/M.label" = { cap = 0, mode = "heap" }
            "my_msgs/M.tags" = { cap = 0, mode = "heap" }
            "my_msgs/M.pts" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_c_message_package("my_msgs", "M", &msg, "h", &resolver).unwrap();
        for member in [
            "rosidl_runtime_c__uint8__Sequence data;",
            "rosidl_runtime_c__String label;",
            "rosidl_runtime_c__String__Sequence tags;",
            "geometry_msgs__msg__Point__Sequence pts;",
        ] {
            assert!(
                pkg.header.contains(member),
                "{member} missing:\n{}",
                pkg.header
            );
        }
        for (what, text) in [("header", &pkg.header), ("source", &pkg.source)] {
            for alloc in [
                "malloc",
                "nros_platform_free",
                "void my_msgs__msg__M__fini(",
            ] {
                assert!(!text.contains(alloc), "{what} still names {alloc}:\n{text}");
            }
        }
        assert!(
            pkg.source
                .contains("geometry_msgs__msg__Point__deserialize_inline")
        );
        assert!(pkg.source.contains("geometry_msgs__msg__Point__init_in("));
    }

    #[test]
    fn test_c_simple_service_generation() {
        let srv = parse_service("int32 a\nint32 b\n---\nint32 sum\n").unwrap();
        let pkg = generate_c_service_package(
            "test_srvs",
            "AddTwoInts",
            &srv,
            "srv123",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();

        assert!(
            pkg.header
                .contains("#ifndef TEST_SRVS__SRV__ADD_TWO_INTS_H_")
        );
        assert!(
            pkg.header
                .contains("typedef struct test_srvs__srv__AddTwoInts_Request {")
        );
        assert!(
            pkg.header
                .contains("typedef struct test_srvs__srv__AddTwoInts_Response {")
        );
        assert!(pkg.header.contains("int32_t a"));
        assert!(pkg.header.contains("int32_t b"));
        assert!(pkg.header.contains("int32_t sum"));
        assert!(pkg.header.contains(
            "extern const struct rclc_service_type_t test_srvs__srv__AddTwoInts__nros_type;"
        ));

        assert!(
            pkg.source
                .contains("test_srvs__srv__AddTwoInts_Request__init_in")
        );
        assert!(
            pkg.source
                .contains("test_srvs__srv__AddTwoInts_Response__init_in")
        );
        assert!(
            pkg.source
                .contains("test_srvs__srv__AddTwoInts_Request__serialize")
        );
        assert!(
            pkg.source
                .contains("test_srvs__srv__AddTwoInts_Response__serialize")
        );
        assert!(
            pkg.source
                .contains("#include \"test_srvs/srv/add_two_ints.h\"")
        );

        assert_eq!(pkg.header_name, "add_two_ints.h");
        assert_eq!(pkg.source_name, "add_two_ints.c");
    }

    #[test]
    fn test_c_simple_action_generation() {
        let action =
            parse_action("int32 order\n---\nint32 result_code\n---\nint32 progress\n").unwrap();
        let pkg = generate_c_action_package(
            "test_actions",
            "Fibonacci",
            &action,
            &crate::rihs::ActionTypeHashes::uniform("act456"),
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();

        assert!(
            pkg.header
                .contains("#ifndef TEST_ACTIONS__ACTION__FIBONACCI_H_")
        );
        assert!(
            pkg.header
                .contains("typedef struct test_actions__action__Fibonacci_Goal {")
        );
        assert!(
            pkg.header
                .contains("typedef struct test_actions__action__Fibonacci_Result {")
        );
        assert!(
            pkg.header
                .contains("typedef struct test_actions__action__Fibonacci_Feedback {")
        );
        assert!(pkg.header.contains("int32_t order"));
        assert!(pkg.header.contains("int32_t result_code"));
        assert!(pkg.header.contains("int32_t progress"));

        assert!(
            pkg.source
                .contains("test_actions__action__Fibonacci_Goal__init_in")
        );
        assert!(
            pkg.source
                .contains("test_actions__action__Fibonacci_Result__init_in")
        );
        assert!(
            pkg.source
                .contains("test_actions__action__Fibonacci_Feedback__init_in")
        );
        assert!(pkg.source.contains(
            ".goal_deserialize = test_actions__action__Fibonacci_Goal__nros_deserialize_erased"
        ));

        assert_eq!(pkg.header_name, "fibonacci.h");
        assert_eq!(pkg.source_name, "fibonacci.c");
    }

    // ========================================================================
    // C++ Code Generation Tests
    // ========================================================================

    #[test]
    fn test_cpp_simple_message_generation() {
        let msg = parse_message("int32 data\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_message_package(
            "std_msgs",
            "Int32",
            &msg,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Check header
        assert!(pkg.header.contains("#ifndef STD_MSGS_MSG_INT32_HPP"));
        assert!(pkg.header.contains("namespace std_msgs { namespace msg {"));
        assert!(pkg.header.contains("struct Int32"));
        assert!(pkg.header.contains("int32_t data"));
        assert!(pkg.header.contains("TYPE_NAME"));
        assert!(pkg.header.contains("TYPE_HASH"));
        assert!(pkg.header.contains("SERIALIZED_SIZE_MAX"));
        assert!(pkg.header.contains("ffi_publish"));
        assert!(pkg.header.contains("ffi_deserialize"));

        // Check split FFI Rust (phase-306 W1): crate-mangled items in the
        // TYPES half; #[no_mangle] exports ONLY in the EXPORTS half.
        assert!(pkg.ffi.types_rs.contains("#[repr(C)]"));
        assert!(pkg.ffi.types_rs.contains("std_msgs_msg_int32_t"));
        assert!(pkg.ffi.types_rs.contains("write_i32"));
        assert!(!pkg.ffi.types_rs.contains("#[unsafe(no_mangle)]"));
        assert!(
            pkg.ffi
                .exports_rs
                .contains("nros_cpp_publish_std_msgs_msg_int32")
        );
        assert!(
            pkg.ffi
                .exports_rs
                .contains("nros_cpp_deserialize_std_msgs_msg_int32")
        );
        assert!(pkg.ffi.exports_rs.contains("#[unsafe(no_mangle)]"));

        // Check filenames
        assert_eq!(pkg.header_name, "std_msgs_msg_int32.hpp");
        assert_eq!(pkg.ffi.types_rs_name, "std_msgs_msg_int32_types.rs");
        assert_eq!(pkg.ffi.exports_rs_name, "std_msgs_msg_int32_exports.rs");
    }

    #[test]
    fn test_cpp_message_with_string() {
        let msg = parse_message("string data\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_message_package(
            "std_msgs",
            "String",
            &msg,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // C++ header should use FixedString
        assert!(pkg.header.contains("rclcpp::FixedString<256>"));
        assert!(pkg.header.contains("fixed_string.hpp"));

        // Rust FFI should use [u8; 256] and write_string
        assert!(pkg.ffi.combined().contains("[u8; 256]"));
        assert!(pkg.ffi.combined().contains("write_string"));
    }

    #[test]
    fn test_cpp_message_with_array() {
        let msg = parse_message("int32[3] values\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_message_package(
            "test_msgs",
            "IntArray",
            &msg,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // C++ header: rosidl's `std::array<int32_t, 3>`, spelled
        // `rclcpp::msg_array` (GitHub #7081).
        assert!(
            pkg.header
                .contains("::rclcpp::msg_array<int32_t, 3> values = {};"),
            "{}",
            pkg.header
        );

        // Rust FFI: [i32; 3] and loop with write_i32
        assert!(pkg.ffi.combined().contains("[i32; 3]"));
        assert!(pkg.ffi.combined().contains("for i in 0..3"));
    }

    #[test]
    fn test_cpp_message_with_sequence() {
        let msg = parse_message("int32[] data\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_message_package(
            "test_msgs",
            "IntSeq",
            &msg,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // C++ header: FixedSequence
        assert!(pkg.header.contains("rclcpp::FixedSequence<int32_t, 64>"));

        // Rust FFI: sequence struct with size + data
        assert!(pkg.ffi.combined().contains("_seq_t"));
        assert!(pkg.ffi.combined().contains("pub size: u32"));
        assert!(pkg.ffi.combined().contains("write_u32"));
    }

    #[test]
    fn test_cpp_per_field_capacity_config() {
        // RFC-0033: header type AND FFI repr must both reflect the resolved cap.
        let msg = parse_message("uint8[] pixels\nstring label\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Frame.pixels" = 921600
            "my_msgs/Frame.label"  = 16
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "Frame", &msg, "h", &resolver).unwrap();

        // Header: configured sequence + string capacities.
        assert!(
            pkg.header
                .contains("rclcpp::FixedSequence<uint8_t, 921600>"),
            "header seq cap:\n{}",
            pkg.header
        );
        assert!(
            pkg.header.contains("rclcpp::FixedString<16>"),
            "header string cap:\n{}",
            pkg.header
        );
        // FFI repr must agree: [u8; 16] string + sequence struct capacity 921600.
        assert!(
            pkg.ffi.combined().contains("[u8; 16]"),
            "ffi string repr:\n{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi.combined().contains("921600"),
            "ffi seq cap:\n{}",
            pkg.ffi.combined()
        );
        assert!(!pkg.header.contains(", 64>"));
        assert!(!pkg.ffi.combined().contains("[u8; 256]"));
    }

    /// #6209 — a nested message whose own capped bound exceeds the old 512 B
    /// per-nested estimate. `SERIALIZED_SIZE_MAX` (and the FFI publish buffer,
    /// which serializes into a stack array of that size) must hold the largest
    /// encoding; with the estimate a full `Inner` failed to serialize.
    #[test]
    fn test_cpp_size_max_covers_a_capped_nested_message() {
        let inner = parse_message("string text\n").unwrap();
        let outer = parse_message("Inner inner\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Inner.text" = 2000
            "#,
        )
        .unwrap();
        let lookup = |name: &str| -> Option<rosidl_parser::Message> {
            matches!(name, "my_msgs/Inner" | "my_msgs/msg/Inner").then(|| inner.clone())
        };
        let pkg = generate_cpp_message_package_with_lookup(
            "my_msgs", "Outer", &outer, "h", &resolver, &lookup,
        )
        .unwrap();
        let num = |key: &str| -> usize {
            let line = pkg
                .header
                .lines()
                .find(|l| l.contains(key))
                .unwrap_or_else(|| panic!("no {key}:\n{}", pkg.header));
            line.rsplit('=')
                .next()
                .unwrap()
                .trim()
                .trim_end_matches(';')
                .parse()
                .unwrap()
        };
        let rx = num("size_t RX_MAX_SERIALIZED_SIZE =");
        let size_max = num("size_t SERIALIZED_SIZE_MAX =");
        // The capped string alone is 2000 bytes: the derived bound sees it.
        assert!(rx > 2000, "derived rx bound {rx}");
        assert!(
            size_max >= rx,
            "SERIALIZED_SIZE_MAX {size_max} < derived rx {rx}"
        );
        assert!(
            pkg.ffi.combined().contains(&format!("[0u8; {size_max}]")),
            "FFI publish buffer is not SERIALIZED_SIZE_MAX:\n{}",
            pkg.ffi.combined()
        );
    }

    /// #5497 — rosidl's `Msg::_<field>_type` member aliases, which ported
    /// rclcpp code names directly.
    #[test]
    fn test_cpp_field_type_aliases() {
        let msg = parse_message("uint8 behavior\nint32[3] xs\nstring label\n").unwrap();
        let pkg = generate_cpp_message_package(
            "my_msgs",
            "MrmState",
            &msg,
            "h",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();
        for field in ["behavior", "xs", "label"] {
            let alias = format!("using _{field}_type = decltype({field});");
            assert!(pkg.header.contains(&alias), "no {alias}:\n{}", pkg.header);
        }
        let srv = rosidl_parser::parse_service("int64 a\n---\nint64 sum\n").unwrap();
        let svc = generate_cpp_service_package(
            "my_msgs",
            "AddTwo",
            &srv,
            "h",
            &crate::config::CapacityResolver::empty(),
        )
        .unwrap();
        assert!(
            svc.header.contains("using _a_type = decltype(a);"),
            "{}",
            svc.header
        );
        assert!(
            svc.header.contains("using _sum_type = decltype(sum);"),
            "{}",
            svc.header
        );
    }

    #[test]
    fn test_cpp_heap_string() {
        // RFC-0033 mode = "heap" on a string → rclcpp::HeapString + nros_cpp_heap_str_t FFI repr.
        let msg = parse_message("string label\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.label" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "M", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.header.contains("rclcpp::HeapString"),
            "header heap string:\n{}",
            pkg.header
        );
        assert!(
            pkg.header.contains("heap_string.hpp"),
            "heap string include missing"
        );
        assert!(
            pkg.ffi.combined().contains("nros_cpp_heap_str_t"),
            "ffi heap string repr:\n{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi.combined().contains("nros_platform_malloc"),
            "{}",
            pkg.ffi.combined()
        );
        assert!(!pkg.ffi.combined().contains("[u8; 256]"));
    }

    #[test]
    fn test_cpp_heap_seq_of_strings() {
        // RFC-0033 heap string[] → rclcpp::HeapSequence<rclcpp::FixedString<N>>
        // (FixedString<N> is char[N], trivially copyable → safe in HeapSequence).
        let msg = parse_message("string[] tags\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.tags" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "M", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.header
                .contains("rclcpp::HeapSequence<rclcpp::FixedString<256>>"),
            "header heap string-seq:\n{}",
            pkg.header
        );
        // FFI heap repr is a pointer to the [u8; N] element; element read_string.
        assert!(
            pkg.ffi.combined().contains("pub data: *mut [u8; 256]"),
            "ffi heap string-seq repr:\n{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi.combined().contains("read_string"),
            "{}",
            pkg.ffi.combined()
        );
    }

    #[test]
    fn test_cpp_heap_seq_of_nested() {
        let msg = parse_message("geometry_msgs/Point[] pts\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.pts" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "M", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.header
                .contains("rclcpp::HeapSequence<geometry_msgs::msg::Point>"),
            "header heap nested-seq:\n{}",
            pkg.header
        );
        assert!(
            pkg.ffi.combined().contains("geometry_msgs_msg_point_t"),
            "ffi heap nested-seq elem repr:\n{}",
            pkg.ffi.combined()
        );
        // issue 0201 — the heap nested-seq deserializer zero-inits the element
        // buffer and tears elements down on a mid-loop error (both deserialize
        // bodies), so nested heap allocations can't strand.
        assert!(
            pkg.ffi.combined().contains("core::ptr::write_bytes"),
            "ffi heap nested-seq missing zero-init:\n{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi
                .combined()
                .contains("teardown_geometry_msgs_msg_point_fields(unsafe { &mut *data.add(j) })"),
            "ffi heap nested-seq error path missing element teardown:\n{}",
            pkg.ffi.combined()
        );
    }

    /// issue 0201 — every generated FFI module carries a recursive heap
    /// teardown fn (the `_fini` analog): heap strings and heap sequences are
    /// freed + nulled, nested-element heap sequences recurse into the
    /// element's teardown, and plain nested fields recurse unconditionally
    /// (empty teardowns inline away).
    #[test]
    fn test_cpp_ffi_teardown_fn() {
        let msg =
            parse_message("geometry_msgs/Point[] pts\nstring label\nuint8[] pixels\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/M.pts" = { cap = 0, mode = "heap" }
            "my_msgs/M.label" = { cap = 0, mode = "heap" }
            "my_msgs/M.pixels" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "M", &msg, "h", &resolver).unwrap();
        assert!(
            pkg.ffi
                .combined()
                .contains("pub fn teardown_my_msgs_msg_m_fields"),
            "teardown fn missing:\n{}",
            pkg.ffi.combined()
        );
        // Heap string: freed + nulled.
        assert!(
            pkg.ffi
                .combined()
                .contains("msg.label.data = core::ptr::null_mut()"),
            "heap string not nulled:\n{}",
            pkg.ffi.combined()
        );
        // Heap nested seq: recurse into the element teardown before the free.
        assert!(
            pkg.ffi.combined().contains(
                "teardown_geometry_msgs_msg_point_fields(unsafe { &mut *msg.pts.data.add(i) })"
            ),
            "nested-element teardown recursion missing:\n{}",
            pkg.ffi.combined()
        );
        // Heap primitive seq: freed + nulled, no recursion.
        assert!(
            pkg.ffi
                .combined()
                .contains("msg.pixels.data = core::ptr::null_mut()"),
            "heap primitive seq not nulled:\n{}",
            pkg.ffi.combined()
        );
        // A heap-free message still gets an (empty) teardown fn.
        let plain = parse_message("int32 x\n").unwrap();
        let plain_resolver = crate::config::CapacityResolver::from_toml_str("").unwrap();
        let plain_pkg =
            generate_cpp_message_package("my_msgs", "Plain", &plain, "h", &plain_resolver).unwrap();
        assert!(
            plain_pkg
                .ffi
                .combined()
                .contains("pub fn teardown_my_msgs_msg_plain_fields"),
            "heap-free message missing empty teardown fn:\n{}",
            plain_pkg.ffi.combined()
        );
    }

    #[test]
    fn test_cpp_heap_primitive_sequence() {
        // RFC-0033 mode = "heap" → rclcpp::HeapSequence<T> header + pointer-trio FFI repr.
        let msg = parse_message("uint8[] pixels\nint32 seq\n").unwrap();
        let resolver = crate::config::CapacityResolver::from_toml_str(
            r#"
            [fields]
            "my_msgs/Frame.pixels" = { cap = 0, mode = "heap" }
            "#,
        )
        .unwrap();
        let pkg = generate_cpp_message_package("my_msgs", "Frame", &msg, "h", &resolver).unwrap();
        // Header: HeapSequence type + include.
        assert!(
            pkg.header.contains("rclcpp::HeapSequence<uint8_t>"),
            "header heap type:\n{}",
            pkg.header
        );
        assert!(
            pkg.header.contains("heap_sequence.hpp"),
            "heap include missing"
        );
        // FFI: pointer-trio repr + shared allocator + heap publish buffer.
        assert!(
            pkg.ffi.combined().contains("pub data: *mut u8"),
            "ffi heap repr:\n{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi.combined().contains("nros_platform_malloc"),
            "{}",
            pkg.ffi.combined()
        );
        assert!(
            pkg.ffi.combined().contains("nros_platform_free"),
            "{}",
            pkg.ffi.combined()
        );
        // No fixed inline array for the heap field.
        assert!(!pkg.ffi.combined().contains("data: [u8; 64]"));
    }

    /// A same-package type is included relative to the including header's own
    /// directory, so it resolves with no `-I <out>/<pkg>` on the path: from a
    /// message (in `msg/`) by bare name, from a service or action (in `srv/`,
    /// `action/`) through `../msg/`. A `"msg/<header>"` spelling broke every
    /// C++ metadata probe that reached such a package without its target.
    #[test]
    fn test_cpp_same_package_include_is_relative_to_the_header() {
        let empty = crate::config::CapacityResolver::empty();
        let msg = parse_message("test_msgs/Inner inner\nInner[] more\n").unwrap();
        let pkg = generate_cpp_message_package("test_msgs", "Outer", &msg, "h", &empty).unwrap();
        assert!(
            pkg.header.contains("#include \"test_msgs_msg_inner.hpp\""),
            "message include not relative to msg/:\n{}",
            pkg.header
        );
        assert!(!pkg.header.contains("#include \"msg/"), "{}", pkg.header);

        let srv = parse_service("Inner request\n---\nInner reply\n").unwrap();
        let pkg =
            generate_cpp_service_package("test_msgs", "Ask", &srv, "TypeHashNotSupported", &empty)
                .unwrap();
        assert!(
            pkg.header
                .contains("#include \"../msg/test_msgs_msg_inner.hpp\""),
            "service include not relative to srv/:\n{}",
            pkg.header
        );
        assert!(!pkg.header.contains("#include \"msg/"), "{}", pkg.header);
    }

    #[test]
    fn test_cpp_simple_service_generation() {
        let srv = parse_service("int32 a\nint32 b\n---\nint32 sum\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_service_package(
            "test_srvs",
            "AddTwoInts",
            &srv,
            type_hash,
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Header checks
        assert!(
            pkg.header
                .contains("#ifndef TEST_SRVS_SRV_ADD_TWO_INTS_HPP")
        );
        assert!(pkg.header.contains("namespace test_srvs { namespace srv {"));
        assert!(pkg.header.contains("struct AddTwoInts"));
        assert!(pkg.header.contains("struct Request"));
        assert!(pkg.header.contains("struct Response"));
        assert!(pkg.header.contains("int32_t a"));
        assert!(pkg.header.contains("int32_t sum"));

        // FFI files
        assert!(pkg.request_ffi.combined().contains("#[repr(C)]"));
        assert!(pkg.response_ffi.combined().contains("#[repr(C)]"));
    }

    #[test]
    fn test_cpp_simple_action_generation() {
        let action =
            parse_action("int32 order\n---\nint32 result_code\n---\nint32 progress\n").unwrap();
        let type_hash = "TypeHashNotSupported";

        let result = generate_cpp_action_package(
            "example_interfaces",
            "Fibonacci",
            &action,
            &crate::rihs::ActionTypeHashes::uniform(type_hash),
            &crate::config::CapacityResolver::empty(),
        );
        assert!(result.is_ok());

        let pkg = result.unwrap();

        // Header checks
        assert!(
            pkg.header
                .contains("#ifndef EXAMPLE_INTERFACES_ACTION_FIBONACCI_HPP")
        );
        assert!(
            pkg.header
                .contains("namespace example_interfaces { namespace action {")
        );
        assert!(pkg.header.contains("struct Fibonacci"));
        assert!(pkg.header.contains("struct Goal"));
        assert!(pkg.header.contains("struct Result"));
        assert!(pkg.header.contains("struct Feedback"));
        assert!(pkg.header.contains("int32_t order"));
        assert!(pkg.header.contains("int32_t result_code"));
        assert!(pkg.header.contains("int32_t progress"));

        // FFI files
        assert!(pkg.goal_ffi.combined().contains("#[repr(C)]"));
        assert!(pkg.result_ffi.combined().contains("#[repr(C)]"));
        assert!(pkg.feedback_ffi.combined().contains("#[repr(C)]"));
    }

    /// phase-403 W7 — an `element_cap` naming a field with no element dimension
    /// stops the build, in EVERY language, rather than being ignored.
    ///
    /// All three funnels are exercised, because a key that fails on the C path
    /// and passes on the Rust one is the class this repo keeps re-fixing: one
    /// gate whose coverage is narrower than the rule it enforces.
    #[test]
    fn an_element_cap_on_a_field_with_no_elements_stops_every_language() {
        let msg = parse_message("string label\n").unwrap();
        let resolver = crate::CapacityResolver::from_toml_str(
            "[fields]\n\"p/M.label\" = { cap = 8, element_cap = 4 }\n",
        )
        .unwrap();
        let deps = BTreeSet::new();

        let rust = generate_nros_message_package("p", "M", &msg, &deps, "0.0.0", "hash", &resolver);
        let c = generate_c_message_package("p", "M", &msg, "hash", &resolver);
        let cpp = generate_cpp_message_package("p", "M", &msg, "hash", &resolver);

        for (lang, err) in [
            ("rust", rust.err().map(|e| e.to_string())),
            ("c", c.err().map(|e| e.to_string())),
            ("cpp", cpp.err().map(|e| e.to_string())),
        ] {
            let err = err.unwrap_or_else(|| panic!("{lang}: expected an error, got Ok"));
            assert!(err.contains("p/M.label"), "{lang}: {err}");
            assert!(err.contains("element_cap"), "{lang}: {err}");
        }

        // The same key on a field that DOES have an element dimension is fine.
        let seq = parse_message("string[] labels\n").unwrap();
        let ok = crate::CapacityResolver::from_toml_str(
            "[fields]\n\"p/M.labels\" = { cap = 8, element_cap = 4 }\n",
        )
        .unwrap();
        assert!(generate_nros_message_package("p", "M", &seq, &deps, "0.0.0", "hash", &ok).is_ok());
        assert!(generate_c_message_package("p", "M", &seq, "hash", &ok).is_ok());
        assert!(generate_cpp_message_package("p", "M", &seq, "hash", &ok).is_ok());
    }
}
