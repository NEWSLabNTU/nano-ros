//! phase-304 W1 (RFC-0056) — REP-2011 RIHS01 type-hash engine.
//!
//! The RIHS01 hash is `SHA-256` of the **canonical type description** (NOT the
//! `.msg` text), formatted `RIHS01_<64 lowercase hex>`. Iron+ uses it in the
//! zenoh data keyexpr + liveliness tokens; Humble uses the
//! `TypeHashNotSupported` placeholder. Distilled from `ros2/rcl`
//! (`type_hash.c`) + `rosidl_runtime_c` — see
//! `docs/research/rep-2011-type-hash.md` for the derivation.
//!
//! This module is the pure ENGINE: given a [`TypeDescription`] (the DAG-closed,
//! type-id-mapped description), it produces the exact "hashable JSON" and the
//! `RIHS01_…` string. Building the [`TypeDescription`] from the parsed
//! `.msg`/`.srv` AST + wiring it into codegen is W1b — kept separate so the
//! byte-exact canonical form is testable against the documented reference
//! (`std_msgs/msg/Int32`) with no parser dependency.

use sha2::{Digest, Sha256};

/// REP-2011 `rosidl_runtime_c__type_description__FieldType` `type_id` values
/// (emitted as DECIMAL in the hashed text). Scalars 1..=18; the array /
/// sequence variants are a scalar id plus a fixed offset.
pub mod type_id {
    pub const NESTED_TYPE: u8 = 1;
    pub const INT8: u8 = 2;
    pub const UINT8: u8 = 3;
    pub const INT16: u8 = 4;
    pub const UINT16: u8 = 5;
    pub const INT32: u8 = 6;
    pub const UINT32: u8 = 7;
    pub const INT64: u8 = 8;
    pub const UINT64: u8 = 9;
    pub const FLOAT: u8 = 10;
    pub const DOUBLE: u8 = 11;
    pub const LONG_DOUBLE: u8 = 12;
    pub const CHAR: u8 = 13;
    pub const WCHAR: u8 = 14;
    pub const BOOLEAN: u8 = 15;
    pub const BYTE: u8 = 16;
    pub const STRING: u8 = 17;
    pub const WSTRING: u8 = 18;
    pub const BOUNDED_STRING: u8 = 21;
    pub const BOUNDED_WSTRING: u8 = 22;

    /// scalar_id + 48 → fixed ARRAY of that scalar.
    pub const ARRAY_OFFSET: u8 = 48;
    /// scalar_id + 96 → BOUNDED_SEQUENCE of that scalar.
    pub const BOUNDED_SEQUENCE_OFFSET: u8 = 96;
    /// scalar_id + 144 → UNBOUNDED_SEQUENCE of that scalar.
    pub const UNBOUNDED_SEQUENCE_OFFSET: u8 = 144;
}

/// One field's type. Mirrors `rosidl_runtime_c__type_description__FieldType`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTypeDesc {
    /// Numeric REP-2011 type id (see [`type_id`]).
    pub type_id: u8,
    /// Array length or sequence upper bound; `0` for a scalar / unbounded.
    pub capacity: u64,
    /// String upper bound; `0` unless a bounded string.
    pub string_capacity: u64,
    /// FQ name for a nested reference (`type_id == NESTED_TYPE` or a
    /// nested-array/sequence); `""` otherwise.
    pub nested_type_name: String,
}

impl FieldTypeDesc {
    /// A plain scalar (no capacity, no nested name).
    pub fn scalar(type_id: u8) -> Self {
        Self {
            type_id,
            capacity: 0,
            string_capacity: 0,
            nested_type_name: String::new(),
        }
    }
}

/// One field of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDesc {
    pub name: String,
    pub ty: FieldTypeDesc,
}

/// A single type's description — `.msg` field order is PRESERVED (never sorted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndividualTypeDescription {
    pub type_name: String,
    pub fields: Vec<FieldDesc>,
}

/// The full, DAG-closed description hashed by RIHS01.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDescription {
    pub type_description: IndividualTypeDescription,
    /// Every transitively-referenced type — the caller supplies them; this
    /// engine sorts them alphabetically by `type_name` (the ONLY sort).
    pub referenced_type_descriptions: Vec<IndividualTypeDescription>,
}

/// JSON-escape a string per the libyaml/JSON rules RIHS uses (double-quoted,
/// with `\"` and `\\` and control-char escapes). Type/field names are plain
/// identifiers in practice, but escape defensively.
fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // `ensure_ascii=True`: control chars AND every non-ASCII char are
            // `\uXXXX`-escaped (Python json.dumps default; matches rosidl).
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let cp = c as u32;
                if cp > 0xffff {
                    // Surrogate pair, as Python emits.
                    let v = cp - 0x10000;
                    out.push_str(&format!(
                        "\\u{:04x}\\u{:04x}",
                        0xd800 + (v >> 10),
                        0xdc00 + (v & 0x3ff)
                    ));
                } else {
                    out.push_str(&format!("\\u{cp:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn emit_field_type(ft: &FieldTypeDesc, out: &mut String) {
    // Fixed key order: type_id, capacity, string_capacity, nested_type_name.
    // Separators match Python `json.dumps(separators=(', ', ': '))` — a space
    // after every ':' and ',' (verified against Jazzy's own hash, NOT the
    // compact form the research doc guessed).
    out.push_str("{\"type_id\": ");
    out.push_str(&ft.type_id.to_string());
    out.push_str(", \"capacity\": ");
    out.push_str(&ft.capacity.to_string());
    out.push_str(", \"string_capacity\": ");
    out.push_str(&ft.string_capacity.to_string());
    out.push_str(", \"nested_type_name\": ");
    json_str(&ft.nested_type_name, out);
    out.push('}');
}

fn emit_individual(itd: &IndividualTypeDescription, out: &mut String) {
    // Fixed key order: type_name, fields. `default_value` is REMOVED before
    // hashing (rosidl `calculate_type_hash`), so it never appears here.
    out.push_str("{\"type_name\": ");
    json_str(&itd.type_name, out);
    out.push_str(", \"fields\": [");
    for (i, f) in itd.fields.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        // Fixed key order: name, type.
        out.push_str("{\"name\": ");
        json_str(&f.name, out);
        out.push_str(", \"type\": ");
        emit_field_type(&f.ty, out);
        out.push('}');
    }
    out.push(']');
    out.push('}');
}

/// The canonical "hashable JSON" — the exact UTF-8 buffer RIHS SHA-256s.
/// Byte-identical to Python `json.dumps(hashable_dict, separators=(', ', ': '),
/// ensure_ascii=True, sort_keys=False)` (rosidl `calculate_type_hash`): a space
/// after every `:` and `,`, ASCII-escaped strings, dict-insertion key order.
/// `referenced_type_descriptions` is sorted alphabetically by `type_name` (the
/// only sort — done when the DAG is built / here). Confirmed against a live
/// Jazzy install for `std_msgs/msg/Int32` (phase-304 W1b).
pub fn to_hashable_json(desc: &TypeDescription) -> String {
    let mut refs = desc.referenced_type_descriptions.clone();
    refs.sort_by(|a, b| a.type_name.cmp(&b.type_name));

    let mut out = String::new();
    // Fixed key order: type_description, referenced_type_descriptions.
    out.push_str("{\"type_description\": ");
    emit_individual(&desc.type_description, &mut out);
    out.push_str(", \"referenced_type_descriptions\": [");
    for (i, r) in refs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        emit_individual(r, &mut out);
    }
    out.push(']');
    out.push('}');
    out
}

// =============================================================================
// AST → TypeDescription (W1b): build the DAG-closed description from a parsed
// `.msg`. Nested types are resolved via a caller-supplied `resolve` callback so
// the builder is testable without the codegen package loader.
// =============================================================================

use rosidl_parser::ast::{FieldType as AstFieldType, Message, PrimitiveType};

/// The REP-2011 scalar `type_id` for a primitive.
fn primitive_id(p: &PrimitiveType) -> u8 {
    match p {
        PrimitiveType::Bool => type_id::BOOLEAN,
        PrimitiveType::Byte => type_id::BYTE,
        // A `.msg` `char` is rosidl's deprecated alias of `uint8`: rosidl_adapter
        // rewrites it to `uint8` on the way to `.idl`, and the hash is computed
        // from the `.idl`, so it is UINT8 here, never REP-2011's CHAR (13). Only
        // the `.msg` parser produces this variant. Issue 1893: PX4's
        // `DebugKeyValue` (`char[10] key`) hashed to a value no Jazzy peer
        // computes, so the bridge's data key matched no subscriber.
        PrimitiveType::Char => type_id::UINT8,
        PrimitiveType::Int8 => type_id::INT8,
        PrimitiveType::UInt8 => type_id::UINT8,
        PrimitiveType::Int16 => type_id::INT16,
        PrimitiveType::UInt16 => type_id::UINT16,
        PrimitiveType::Int32 => type_id::INT32,
        PrimitiveType::UInt32 => type_id::UINT32,
        PrimitiveType::Int64 => type_id::INT64,
        PrimitiveType::UInt64 => type_id::UINT64,
        PrimitiveType::Float32 => type_id::FLOAT,
        PrimitiveType::Float64 => type_id::DOUBLE,
    }
}

/// Fully-qualified `pkg/msg/Name` for a namespaced element. `same_pkg` supplies
/// the current message's package when the reference omits it (a same-package
/// `Name` field).
fn namespaced_fqn(package: &Option<String>, name: &str, same_pkg: &str) -> String {
    let pkg = package.as_deref().unwrap_or(same_pkg);
    // Already-qualified names (`pkg/msg/Name`) pass through.
    if name.contains('/') {
        name.to_string()
    } else {
        format!("{pkg}/msg/{name}")
    }
}

/// The *element* base for the array/sequence offset scheme: the scalar id, its
/// string capacity, and the nested FQN (empty for non-nested). A bounded
/// string is the BOUNDED id (21, or 22 for a wide one) wherever it appears,
/// alone or as the element of an array or sequence, with the bound in
/// `string_capacity`: ROS Jazzy hashes `string<8>[4]` as 21 + 48 = 69 and
/// `sequence<string<20>>` as 21 + 144 = 165 (the corpus package
/// `idl_only_msgs` carries both, with the hashes ROS computed).
fn element_base(ft: &AstFieldType, same_pkg: &str) -> (u8, u64, String) {
    match ft {
        AstFieldType::Primitive(p) => (primitive_id(p), 0, String::new()),
        AstFieldType::String => (type_id::STRING, 0, String::new()),
        AstFieldType::BoundedString(n) => (type_id::BOUNDED_STRING, *n as u64, String::new()),
        AstFieldType::WString => (type_id::WSTRING, 0, String::new()),
        AstFieldType::BoundedWString(n) => (type_id::BOUNDED_WSTRING, *n as u64, String::new()),
        AstFieldType::NamespacedType { package, name } => (
            type_id::NESTED_TYPE,
            0,
            namespaced_fqn(package, name, same_pkg),
        ),
        // Nested collections (array-of-sequence etc.) are not valid ROS `.msg`
        // field types — the parser never produces them; treat defensively as a
        // nested reference to the inner element's base.
        AstFieldType::Array { element_type, .. }
        | AstFieldType::Sequence { element_type }
        | AstFieldType::BoundedSequence { element_type, .. } => {
            element_base(element_type, same_pkg)
        }
    }
}

/// Map one parsed field type to its REP-2011 [`FieldTypeDesc`]. `same_pkg` is
/// the enclosing message's package (for same-package nested refs).
pub fn field_type_desc(ft: &AstFieldType, same_pkg: &str) -> FieldTypeDesc {
    match ft {
        AstFieldType::Array { element_type, size } => {
            let (base, str_cap, nested) = element_base(element_type, same_pkg);
            FieldTypeDesc {
                type_id: base + type_id::ARRAY_OFFSET,
                capacity: *size as u64,
                string_capacity: str_cap,
                nested_type_name: nested,
            }
        }
        AstFieldType::BoundedSequence {
            element_type,
            max_size,
        } => {
            let (base, str_cap, nested) = element_base(element_type, same_pkg);
            FieldTypeDesc {
                type_id: base + type_id::BOUNDED_SEQUENCE_OFFSET,
                capacity: *max_size as u64,
                string_capacity: str_cap,
                nested_type_name: nested,
            }
        }
        AstFieldType::Sequence { element_type } => {
            let (base, str_cap, nested) = element_base(element_type, same_pkg);
            FieldTypeDesc {
                type_id: base + type_id::UNBOUNDED_SEQUENCE_OFFSET,
                capacity: 0,
                string_capacity: str_cap,
                nested_type_name: nested,
            }
        }
        // Scalar (non-collection) cases via the shared element base.
        _ => {
            let (id, str_cap, nested) = element_base(ft, same_pkg);
            FieldTypeDesc {
                type_id: id,
                capacity: 0,
                string_capacity: str_cap,
                nested_type_name: nested,
            }
        }
    }
}

/// One message's [`IndividualTypeDescription`] (constants are NOT part of the
/// type description — only fields, in source order).
pub fn message_to_individual(type_name: &str, msg: &Message) -> IndividualTypeDescription {
    let same_pkg = type_name.split('/').next().unwrap_or("");
    let fields: Vec<FieldDesc> = msg
        .fields
        .iter()
        .map(|f| FieldDesc {
            name: f.name.clone(),
            ty: field_type_desc(&f.field_type, same_pkg),
        })
        .collect();
    // rosidl adds `uint8 structure_needs_at_least_one_member` to any message with
    // no fields (e.g. an empty action feedback), and the hash sees it. Only
    // triggers for genuinely-empty types — non-empty types are unaffected.
    let fields = if fields.is_empty() {
        vec![FieldDesc {
            name: "structure_needs_at_least_one_member".to_string(),
            ty: FieldTypeDesc::scalar(type_id::UINT8),
        }]
    } else {
        fields
    };
    IndividualTypeDescription {
        type_name: type_name.to_string(),
        fields,
    }
}

/// Collect the FQNs of every nested type a message references (`pkg/msg/Name`).
fn nested_refs(itd: &IndividualTypeDescription) -> Vec<String> {
    itd.fields
        .iter()
        .filter(|f| !f.ty.nested_type_name.is_empty())
        .map(|f| f.ty.nested_type_name.clone())
        .collect()
}

/// Build the DAG-closed [`TypeDescription`] for `type_name` + its parsed
/// `Message`, resolving every transitively-referenced type via `resolve`
/// (`fqn → Message`). Referenced types are de-duplicated; the engine sorts them
/// at hash time. `resolve` returning `None` for a referenced type is an error
/// (the description would be incomplete → a wrong hash).
pub fn build_type_description(
    type_name: &str,
    msg: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<TypeDescription, String> {
    let top = message_to_individual(type_name, msg);

    // BFS over nested refs, keeping insertion order stable (sort happens at
    // hash time); a `seen` set de-dups the DAG.
    let mut referenced: Vec<IndividualTypeDescription> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    seen.insert(type_name.to_string()); // self-ref is never repeated in referenced
    let mut queue: std::collections::VecDeque<String> = nested_refs(&top).into_iter().collect();

    while let Some(fqn) = queue.pop_front() {
        if !seen.insert(fqn.clone()) {
            continue;
        }
        let nested_msg = resolve(&fqn).ok_or_else(|| {
            format!("RIHS: cannot resolve nested type '{fqn}' referenced from '{type_name}'")
        })?;
        let itd = message_to_individual(&fqn, &nested_msg);
        for r in nested_refs(&itd) {
            if !seen.contains(&r) {
                queue.push_back(r);
            }
        }
        referenced.push(itd);
    }

    Ok(TypeDescription {
        type_description: top,
        referenced_type_descriptions: referenced,
    })
}

// =============================================================================
// Service / action `_Event` synthesis (W1c). rcl hashes the WHOLE service/action
// type-description DAG, which includes rosidl-synthesized members
// (`_Request`/`_Response`/`_Event`, and for actions two nested services). The
// exact shapes are captured byte-for-byte from live Jazzy — see
// `docs/research/rep-2011-type-hash.md` §3a/§3b. The fixed built-ins
// (`service_msgs/ServiceEventInfo`, `builtin_interfaces/Time`,
// `unique_identifier_msgs/UUID`) are EMBEDDED as constants so the hash needs no
// ament dependency.
// =============================================================================

use rosidl_parser::ast::Field;

fn mk_field(name: &str, ft: AstFieldType) -> Field {
    Field {
        field_type: ft,
        name: name.to_string(),
        default_value: None,
    }
}

/// A NESTED_TYPE field whose target is a fully-qualified name (contains `/`, so
/// [`namespaced_fqn`] passes it through verbatim — lets us name `pkg/srv/…`).
fn nested_field(name: &str, fqn: &str) -> Field {
    mk_field(
        name,
        AstFieldType::NamespacedType {
            package: None,
            name: fqn.to_string(),
        },
    )
}

/// A `<Nested>[<=1]` field (bounded sequence of a nested type, capacity 1 — the
/// `_Event` request/response shape, REP-2011 type_id 97).
fn bounded1_nested_field(name: &str, fqn: &str) -> Field {
    mk_field(
        name,
        AstFieldType::BoundedSequence {
            element_type: Box::new(AstFieldType::NamespacedType {
                package: None,
                name: fqn.to_string(),
            }),
            max_size: 1,
        },
    )
}

fn synth_msg(fields: Vec<Field>) -> Message {
    Message {
        fields,
        constants: vec![],
    }
}

/// Canonical `builtin_interfaces/msg/Time` (`int32 sec`, `uint32 nanosec`).
fn builtin_time_msg() -> Message {
    synth_msg(vec![
        mk_field("sec", AstFieldType::Primitive(PrimitiveType::Int32)),
        mk_field("nanosec", AstFieldType::Primitive(PrimitiveType::UInt32)),
    ])
}

/// Canonical `service_msgs/msg/ServiceEventInfo` — the fixed rosidl service-event
/// header. `char[16] client_gid` maps to `uint8[16]` (rosidl `char`→uint8, id
/// 51). Constants (REQUEST_SENT…) are NOT part of the type description.
fn service_event_info_msg() -> Message {
    synth_msg(vec![
        mk_field("event_type", AstFieldType::Primitive(PrimitiveType::UInt8)),
        nested_field("stamp", "builtin_interfaces/msg/Time"),
        mk_field(
            "client_gid",
            AstFieldType::Array {
                element_type: Box::new(AstFieldType::Primitive(PrimitiveType::UInt8)),
                size: 16,
            },
        ),
        mk_field(
            "sequence_number",
            AstFieldType::Primitive(PrimitiveType::Int64),
        ),
    ])
}

/// Canonical `unique_identifier_msgs/msg/UUID` (`uint8[16] uuid`).
fn uuid_msg() -> Message {
    synth_msg(vec![mk_field(
        "uuid",
        AstFieldType::Array {
            element_type: Box::new(AstFieldType::Primitive(PrimitiveType::UInt8)),
            size: 16,
        },
    )])
}

/// Canonical `action_msgs/msg/GoalInfo` (`UUID goal_id`, `Time stamp`).
fn goal_info_msg() -> Message {
    synth_msg(vec![
        nested_field("goal_id", "unique_identifier_msgs/msg/UUID"),
        nested_field("stamp", "builtin_interfaces/msg/Time"),
    ])
}

/// Canonical `action_msgs/msg/GoalStatus` (`GoalInfo goal_info`, `int8 status`);
/// the `STATUS_*` constants are not part of the type description.
fn goal_status_msg() -> Message {
    synth_msg(vec![
        nested_field("goal_info", "action_msgs/msg/GoalInfo"),
        mk_field("status", AstFieldType::Primitive(PrimitiveType::Int8)),
    ])
}

/// Canonical `action_msgs/msg/GoalStatusArray` (`GoalStatus[] status_list`).
fn goal_status_array_msg() -> Message {
    synth_msg(vec![mk_field(
        "status_list",
        AstFieldType::Sequence {
            element_type: Box::new(AstFieldType::NamespacedType {
                package: None,
                name: "action_msgs/msg/GoalStatus".to_string(),
            }),
        },
    )])
}

/// Canonical `action_msgs/srv/CancelGoal` request (`GoalInfo goal_info`) and
/// response (`int8 return_code`, `GoalInfo[] goals_canceling`; `ERROR_*`
/// constants are not part of the type description).
fn cancel_goal_request_msg() -> Message {
    synth_msg(vec![nested_field("goal_info", "action_msgs/msg/GoalInfo")])
}
fn cancel_goal_response_msg() -> Message {
    synth_msg(vec![
        mk_field("return_code", AstFieldType::Primitive(PrimitiveType::Int8)),
        mk_field(
            "goals_canceling",
            AstFieldType::Sequence {
                element_type: Box::new(AstFieldType::NamespacedType {
                    package: None,
                    name: "action_msgs/msg/GoalInfo".to_string(),
                }),
            },
        ),
    ])
}

/// A `resolve` that first serves the embedded service-event built-ins
/// (ServiceEventInfo, Time, UUID), then falls back to the caller's resolver for
/// everything nested inside the user request/response/goal/... messages.
fn with_builtins<'a>(
    resolve: &'a (impl Fn(&str) -> Option<Message> + 'a),
) -> impl Fn(&str) -> Option<Message> + 'a {
    move |fqn: &str| match fqn {
        "service_msgs/msg/ServiceEventInfo" => Some(service_event_info_msg()),
        "builtin_interfaces/msg/Time" => Some(builtin_time_msg()),
        "unique_identifier_msgs/msg/UUID" => Some(uuid_msg()),
        "action_msgs/msg/GoalInfo" => Some(goal_info_msg()),
        "action_msgs/msg/GoalStatus" => Some(goal_status_msg()),
        other => resolve(other),
    }
}

/// The synthesized `<pkg>/srv/<Srv>_Event` message (REP-2011 §3a):
/// `{ info: ServiceEventInfo, request: <Srv>_Request[<=1], response: <Srv>_Response[<=1] }`.
fn service_event_msg(req_fqn: &str, resp_fqn: &str) -> Message {
    synth_msg(vec![
        nested_field("info", "service_msgs/msg/ServiceEventInfo"),
        bounded1_nested_field("request", req_fqn),
        bounded1_nested_field("response", resp_fqn),
    ])
}

/// Build the DAG-closed [`TypeDescription`] for a SERVICE `<pkg>/srv/<Srv>` from
/// its parsed request/response messages. The top-level has three `NESTED_TYPE`
/// members (`request_message`/`response_message`/`event_message`); the `_Event`
/// closes over the embedded `ServiceEventInfo`/`Time`. `resolve` covers types
/// nested INSIDE the user request/response (cross-package). Reproduces Jazzy's
/// service hash byte-for-byte (see the SetBool fixtures).
pub fn build_service_type_description(
    package: &str,
    srv_name: &str,
    request: &Message,
    response: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<TypeDescription, String> {
    let base = format!("{package}/srv/{srv_name}");
    let req_fqn = format!("{base}_Request");
    let resp_fqn = format!("{base}_Response");
    let event_fqn = format!("{base}_Event");

    let top = synth_msg(vec![
        nested_field("request_message", &req_fqn),
        nested_field("response_message", &resp_fqn),
        nested_field("event_message", &event_fqn),
    ]);
    let event = service_event_msg(&req_fqn, &resp_fqn);
    let request = request.clone();
    let response = response.clone();
    let builtins = with_builtins(&resolve);
    let combined = |fqn: &str| -> Option<Message> {
        if fqn == req_fqn {
            Some(request.clone())
        } else if fqn == resp_fqn {
            Some(response.clone())
        } else if fqn == event_fqn {
            Some(event.clone())
        } else {
            builtins(fqn)
        }
    };
    build_type_description(&base, &top, combined)
}

/// The `RIHS01_…` for a service's `<Srv>_Request` / `<Srv>_Response` standalone
/// type (each is a top-level type_name with its own hash on the wire). `suffix`
/// is `"_Request"` / `"_Response"`; `msg` the parsed request/response.
pub fn service_member_type_description(
    package: &str,
    srv_name: &str,
    suffix: &str,
    msg: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<TypeDescription, String> {
    let fqn = format!("{package}/srv/{srv_name}{suffix}");
    build_type_description(&fqn, msg, with_builtins(&resolve))
}

/// The synthesized member messages of an action `<pkg>/action/<A>` (REP-2011
/// §3b). Assembled from the parsed goal/result/feedback + the rosidl action
/// conventions (goal_id/accepted/status wrappers + the two nested services).
/// Returns `(top, [(fqn, message)…])` — the top-level action description and
/// every synthesized member the resolver must serve.
fn action_members(
    package: &str,
    action_name: &str,
    goal: &Message,
    result: &Message,
    feedback: &Message,
) -> (Message, Vec<(String, Message)>) {
    let base = format!("{package}/action/{action_name}");
    let goal_fqn = format!("{base}_Goal");
    let result_fqn = format!("{base}_Result");
    let feedback_fqn = format!("{base}_Feedback");
    let send_goal_fqn = format!("{base}_SendGoal");
    let get_result_fqn = format!("{base}_GetResult");
    let feedback_msg_fqn = format!("{base}_FeedbackMessage");
    let send_goal_req_fqn = format!("{send_goal_fqn}_Request");
    let send_goal_resp_fqn = format!("{send_goal_fqn}_Response");
    let get_result_req_fqn = format!("{get_result_fqn}_Request");
    let get_result_resp_fqn = format!("{get_result_fqn}_Response");

    // _SendGoal service: Request = UUID goal_id + <A>_Goal goal; Response =
    // bool accepted + Time stamp.
    let send_goal_req = synth_msg(vec![
        nested_field("goal_id", "unique_identifier_msgs/msg/UUID"),
        nested_field("goal", &goal_fqn),
    ]);
    let send_goal_resp = synth_msg(vec![
        mk_field("accepted", AstFieldType::Primitive(PrimitiveType::Bool)),
        nested_field("stamp", "builtin_interfaces/msg/Time"),
    ]);
    // _GetResult service: Request = UUID goal_id; Response = int8 status +
    // <A>_Result result.
    let get_result_req = synth_msg(vec![nested_field(
        "goal_id",
        "unique_identifier_msgs/msg/UUID",
    )]);
    let get_result_resp = synth_msg(vec![
        mk_field("status", AstFieldType::Primitive(PrimitiveType::Int8)),
        nested_field("result", &result_fqn),
    ]);
    // _FeedbackMessage = UUID goal_id + <A>_Feedback feedback.
    let feedback_message = synth_msg(vec![
        nested_field("goal_id", "unique_identifier_msgs/msg/UUID"),
        nested_field("feedback", &feedback_fqn),
    ]);
    // The two nested SERVICES' top-level 3-member descriptions.
    let svc_top = |req: &str, resp: &str, event: &str| {
        synth_msg(vec![
            nested_field("request_message", req),
            nested_field("response_message", resp),
            nested_field("event_message", event),
        ])
    };
    let send_goal_service = svc_top(
        &send_goal_req_fqn,
        &send_goal_resp_fqn,
        &format!("{send_goal_fqn}_Event"),
    );
    let get_result_service = svc_top(
        &get_result_req_fqn,
        &get_result_resp_fqn,
        &format!("{get_result_fqn}_Event"),
    );

    let top = synth_msg(vec![
        nested_field("goal", &goal_fqn),
        nested_field("result", &result_fqn),
        nested_field("feedback", &feedback_fqn),
        nested_field("send_goal_service", &send_goal_fqn),
        nested_field("get_result_service", &get_result_fqn),
        nested_field("feedback_message", &feedback_msg_fqn),
    ]);

    let members = vec![
        (goal_fqn, goal.clone()),
        (result_fqn, result.clone()),
        (feedback_fqn, feedback.clone()),
        (send_goal_fqn.clone(), send_goal_service),
        (get_result_fqn.clone(), get_result_service),
        (feedback_msg_fqn, feedback_message),
        (
            format!("{send_goal_fqn}_Event"),
            service_event_msg(&send_goal_req_fqn, &send_goal_resp_fqn),
        ),
        (send_goal_req_fqn, send_goal_req),
        (send_goal_resp_fqn, send_goal_resp),
        (
            format!("{get_result_fqn}_Event"),
            service_event_msg(&get_result_req_fqn, &get_result_resp_fqn),
        ),
        (get_result_req_fqn, get_result_req),
        (get_result_resp_fqn, get_result_resp),
    ];
    (top, members)
}

/// The nine REP-2011 hashes an action emits — one per generated struct plus the
/// action itself. Each is the standalone hash of that top-level type_name.
#[derive(Debug, Clone)]
pub struct ActionTypeHashes {
    pub goal: String,
    pub result: String,
    pub feedback: String,
    pub send_goal_request: String,
    pub send_goal_response: String,
    pub get_result_request: String,
    pub get_result_response: String,
    pub feedback_message: String,
    pub action: String,
    /// Hash of the `<Action>_SendGoal` SERVICE (the 3-member request/response/
    /// event top) — what rmw_zenoh puts in the send_goal service keyexpr, so a
    /// stock rmw_zenoh_cpp client matches a nano-ros action server (issue #0292).
    pub send_goal_service: String,
    /// Hash of the `<Action>_GetResult` SERVICE (issue #0292).
    pub get_result_service: String,
    /// Hash of the standard `action_msgs/srv/CancelGoal` SERVICE — the type
    /// every action's `cancel_goal` endpoint is keyed on (issue 1913). The same
    /// for every action; carried here so all five endpoint hashes come from
    /// one place.
    pub cancel_goal_service: String,
    /// Hash of the standard `action_msgs/msg/GoalStatusArray` — the type every
    /// action's `status` topic is keyed on (issue 1913).
    pub status_message: String,
}

impl ActionTypeHashes {
    /// Every member set to one value — the Humble `TypeHashNotSupported`
    /// sentinel, or a test placeholder. One constructor, so a field added here
    /// cannot be missed at a call site that spelled all of them out.
    pub fn uniform(h: &str) -> Self {
        let h = || h.to_string();
        Self {
            goal: h(),
            result: h(),
            feedback: h(),
            send_goal_request: h(),
            send_goal_response: h(),
            get_result_request: h(),
            get_result_response: h(),
            feedback_message: h(),
            action: h(),
            send_goal_service: h(),
            get_result_service: h(),
            cancel_goal_service: h(),
            status_message: h(),
        }
    }
}

/// Issue 1913 — the `action_msgs/srv/CancelGoal` service hash, from the
/// embedded canonical definition (no ament dependency).
pub fn cancel_goal_service_hash() -> Result<String, String> {
    let none = |_: &str| None;
    let desc = build_service_type_description(
        "action_msgs",
        "CancelGoal",
        &cancel_goal_request_msg(),
        &cancel_goal_response_msg(),
        none,
    )?;
    Ok(rihs01(&desc))
}

/// Issue 1913 — the `action_msgs/msg/GoalStatusArray` hash, from the embedded
/// canonical definition.
pub fn goal_status_array_hash() -> Result<String, String> {
    let none = |_: &str| None;
    let builtins = with_builtins(&none);
    let desc = build_type_description(
        "action_msgs/msg/GoalStatusArray",
        &goal_status_array_msg(),
        builtins,
    )?;
    Ok(rihs01(&desc))
}

/// Compute all nine action hashes (§3b) from the parsed goal/result/feedback.
/// `resolve` covers user types nested inside goal/result/feedback.
// `&combined` is reused across every `hash_member` call — clippy's
// move-it suggestion would break the loop.
#[allow(clippy::needless_borrows_for_generic_args)]
pub fn action_type_hashes(
    package: &str,
    action_name: &str,
    goal: &Message,
    result: &Message,
    feedback: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<ActionTypeHashes, String> {
    let base = format!("{package}/action/{action_name}");
    let (top, members) = action_members(package, action_name, goal, result, feedback);
    let builtins = with_builtins(&resolve);
    let combined = |fqn: &str| -> Option<Message> {
        members
            .iter()
            .find(|(k, _)| k == fqn)
            .map(|(_, m)| m.clone())
            .or_else(|| builtins(fqn))
    };
    let hash_member = |suffix: &str| -> Result<String, String> {
        let fqn = format!("{base}{suffix}");
        let msg = members
            .iter()
            .find(|(k, _)| *k == fqn)
            .map(|(_, m)| m.clone())
            .ok_or_else(|| format!("RIHS: action member '{fqn}' not synthesized"))?;
        Ok(rihs01(&build_type_description(&fqn, &msg, &combined)?))
    };
    Ok(ActionTypeHashes {
        goal: hash_member("_Goal")?,
        result: hash_member("_Result")?,
        feedback: hash_member("_Feedback")?,
        send_goal_request: hash_member("_SendGoal_Request")?,
        send_goal_response: hash_member("_SendGoal_Response")?,
        get_result_request: hash_member("_GetResult_Request")?,
        get_result_response: hash_member("_GetResult_Response")?,
        feedback_message: hash_member("_FeedbackMessage")?,
        action: rihs01(&build_type_description(&base, &top, &combined)?),
        // The `_SendGoal` / `_GetResult` members ARE the 3-member service tops
        // (`action_members`), so hashing them yields the SERVICE hashes.
        send_goal_service: hash_member("_SendGoal")?,
        get_result_service: hash_member("_GetResult")?,
        cancel_goal_service: cancel_goal_service_hash()?,
        status_message: goal_status_array_hash()?,
    })
}

/// Every type a SERVICE `<pkg>/srv/<Srv>` defines -- the service itself,
/// `_Request`, `_Response` and `_Event` -- by full type name, with its hash:
/// the entries of `type_hashes` in the type description ROS installs for the
/// service, less the other packages' types it references.
pub fn service_type_hashes(
    package: &str,
    srv_name: &str,
    request: &Message,
    response: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let base = format!("{package}/srv/{srv_name}");
    let req_fqn = format!("{base}_Request");
    let resp_fqn = format!("{base}_Response");
    let event_fqn = format!("{base}_Event");
    let builtins = with_builtins(&resolve);
    let members = |fqn: &str| -> Option<Message> {
        if fqn == req_fqn {
            Some(request.clone())
        } else if fqn == resp_fqn {
            Some(response.clone())
        } else {
            builtins(fqn)
        }
    };
    let mut out = std::collections::BTreeMap::new();
    out.insert(
        base.clone(),
        rihs01(&build_service_type_description(
            package, srv_name, request, response, &resolve,
        )?),
    );
    out.insert(
        req_fqn.clone(),
        rihs01(&build_type_description(&req_fqn, request, members)?),
    );
    out.insert(
        resp_fqn.clone(),
        rihs01(&build_type_description(&resp_fqn, response, members)?),
    );
    let event = service_event_msg(&req_fqn, &resp_fqn);
    out.insert(
        event_fqn.clone(),
        rihs01(&build_type_description(&event_fqn, &event, members)?),
    );
    Ok(out)
}

/// Every type an ACTION `<pkg>/action/<A>` defines -- the action, its goal,
/// result and feedback, the feedback message, and the two services with their
/// requests, responses and events -- by full type name, with its hash: the
/// same-package entries of `type_hashes` in the type description ROS installs
/// for the action. [`action_type_hashes`] names the subset the generated code
/// carries.
pub fn action_all_type_hashes(
    package: &str,
    action_name: &str,
    goal: &Message,
    result: &Message,
    feedback: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let base = format!("{package}/action/{action_name}");
    let (top, members) = action_members(package, action_name, goal, result, feedback);
    let builtins = with_builtins(&resolve);
    let combined = |fqn: &str| -> Option<Message> {
        members
            .iter()
            .find(|(k, _)| k == fqn)
            .map(|(_, m)| m.clone())
            .or_else(|| builtins(fqn))
    };
    let mut out = std::collections::BTreeMap::new();
    out.insert(
        base.clone(),
        rihs01(&build_type_description(&base, &top, combined)?),
    );
    let own = format!("{base}_");
    for (fqn, msg) in &members {
        if fqn.starts_with(&own) {
            out.insert(
                fqn.clone(),
                rihs01(&build_type_description(fqn, msg, combined)?),
            );
        }
    }
    Ok(out)
}

/// Build the DAG-closed [`TypeDescription`] for an ACTION `<pkg>/action/<A>` from
/// its parsed goal/result/feedback messages (REP-2011 §3b — six top-level
/// members, two nested service triads). Reproduces Jazzy's action hash
/// byte-for-byte (see the LookupTransform fixtures). `resolve` covers user types
/// nested inside goal/result/feedback (e.g. `geometry_msgs`, `builtin_interfaces/Duration`).
pub fn build_action_type_description(
    package: &str,
    action_name: &str,
    goal: &Message,
    result: &Message,
    feedback: &Message,
    resolve: impl Fn(&str) -> Option<Message>,
) -> Result<TypeDescription, String> {
    let base = format!("{package}/action/{action_name}");
    let (top, members) = action_members(package, action_name, goal, result, feedback);
    let builtins = with_builtins(&resolve);
    let combined = |fqn: &str| -> Option<Message> {
        members
            .iter()
            .find(|(k, _)| k == fqn)
            .map(|(_, m)| m.clone())
            .or_else(|| builtins(fqn))
    };
    build_type_description(&base, &top, combined)
}

/// Compute the `RIHS01_<64 hex>` type hash of a canonical [`TypeDescription`].
pub fn rihs01(desc: &TypeDescription) -> String {
    let json = to_hashable_json(desc);
    let digest = Sha256::digest(json.as_bytes());
    let mut s = String::with_capacity(71);
    s.push_str("RIHS01_");
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented `std_msgs/msg/Int32` canonical JSON (research doc §3):
    /// `.msg` is a single `int32 data` field, no referenced types.
    #[test]
    fn int32_canonical_json_matches_the_documented_reference() {
        let desc = TypeDescription {
            type_description: IndividualTypeDescription {
                type_name: "std_msgs/msg/Int32".to_string(),
                fields: vec![FieldDesc {
                    name: "data".to_string(),
                    ty: FieldTypeDesc::scalar(type_id::INT32),
                }],
            },
            referenced_type_descriptions: vec![],
        };
        // Byte-identical to Jazzy's `json.dumps(separators=(', ', ': '))` form
        // (a space after every ':' and ','); default_value removed.
        let expected = "{\"type_description\": {\"type_name\": \"std_msgs/msg/Int32\", \"fields\": [{\"name\": \"data\", \"type\": {\"type_id\": 6, \"capacity\": 0, \"string_capacity\": 0, \"nested_type_name\": \"\"}}]}, \"referenced_type_descriptions\": []}";
        assert_eq!(to_hashable_json(&desc), expected);
    }

    #[test]
    fn rihs01_has_the_right_shape_and_is_deterministic() {
        let desc = TypeDescription {
            type_description: IndividualTypeDescription {
                type_name: "std_msgs/msg/Int32".to_string(),
                fields: vec![FieldDesc {
                    name: "data".to_string(),
                    ty: FieldTypeDesc::scalar(type_id::INT32),
                }],
            },
            referenced_type_descriptions: vec![],
        };
        let h = rihs01(&desc);
        assert!(h.starts_with("RIHS01_"));
        assert_eq!(h.len(), 71);
        assert!(
            h[7..]
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        // Deterministic: same input → same hash.
        assert_eq!(h, rihs01(&desc));
        // CONFIRMED against a live ROS 2 Jazzy install (phase-304 W1b, via
        // `docker run ros:jazzy-ros-base cat
        // /opt/ros/jazzy/share/std_msgs/msg/Int32.json` → `type_hashes[0]`).
        // This is the REAL REP-2011 hash, not just a deterministic snapshot — a
        // diff here is a genuine wire-break.
        assert_eq!(
            h,
            "RIHS01_b6578ded3c58c626cfe8d1a6fb6e04f706f97e9f03d2727c9ff4e74b1cef0deb"
        );
    }

    /// Referenced types are sorted alphabetically by `type_name`; fields keep
    /// source order.
    #[test]
    fn referenced_types_sort_alphabetically_fields_do_not() {
        let mk = |n: &str| IndividualTypeDescription {
            type_name: n.to_string(),
            fields: vec![],
        };
        let desc = TypeDescription {
            type_description: IndividualTypeDescription {
                type_name: "p/msg/Top".to_string(),
                // Fields in a deliberately non-alphabetical order — must be kept.
                fields: vec![
                    FieldDesc {
                        name: "zzz".to_string(),
                        ty: FieldTypeDesc::scalar(type_id::UINT8),
                    },
                    FieldDesc {
                        name: "aaa".to_string(),
                        ty: FieldTypeDesc::scalar(type_id::UINT8),
                    },
                ],
            },
            referenced_type_descriptions: vec![mk("b/msg/B"), mk("a/msg/A")],
        };
        let json = to_hashable_json(&desc);
        // referenced sorted: a/msg/A before b/msg/B.
        let a = json.find("a/msg/A").unwrap();
        let b = json.find("b/msg/B").unwrap();
        assert!(a < b, "referenced types must be alphabetical: {json}");
        // fields NOT sorted: zzz before aaa (source order).
        let z = json.find("zzz").unwrap();
        let aa = json.find("aaa").unwrap();
        assert!(z < aa, "fields must keep source order: {json}");
    }

    // --- W1b: AST → TypeDescription ---
    use rosidl_parser::ast::{Field, FieldType as Ast, Message, PrimitiveType};

    fn field(name: &str, ft: Ast) -> Field {
        Field {
            field_type: ft,
            name: name.to_string(),
            default_value: None,
        }
    }

    #[test]
    fn field_type_desc_maps_primitives_arrays_sequences_strings() {
        // int32 → scalar id 6.
        assert_eq!(
            field_type_desc(&Ast::Primitive(PrimitiveType::Int32), "p"),
            FieldTypeDesc::scalar(type_id::INT32)
        );
        // int32[4] → 6+48 = 54, capacity 4.
        assert_eq!(
            field_type_desc(
                &Ast::Array {
                    element_type: Box::new(Ast::Primitive(PrimitiveType::Int32)),
                    size: 4
                },
                "p"
            ),
            FieldTypeDesc {
                type_id: 54,
                capacity: 4,
                string_capacity: 0,
                nested_type_name: String::new()
            }
        );
        // string<=20[] → 21+144 = 165, string_capacity 20: the bounded id is
        // the element base (ROS Jazzy, the `idl_only_msgs` corpus package).
        assert_eq!(
            field_type_desc(
                &Ast::Sequence {
                    element_type: Box::new(Ast::BoundedString(20))
                },
                "p"
            ),
            FieldTypeDesc {
                type_id: 165,
                capacity: 0,
                string_capacity: 20,
                nested_type_name: String::new()
            }
        );
        // bare string<=20 → the distinct scalar id 21.
        assert_eq!(
            field_type_desc(&Ast::BoundedString(20), "p"),
            FieldTypeDesc {
                type_id: type_id::BOUNDED_STRING,
                capacity: 0,
                string_capacity: 20,
                nested_type_name: String::new()
            }
        );
        // a same-package nested ref → NESTED_TYPE + `p/msg/Name`.
        assert_eq!(
            field_type_desc(
                &Ast::NamespacedType {
                    package: None,
                    name: "Vector3".to_string()
                },
                "geometry_msgs"
            ),
            FieldTypeDesc {
                type_id: type_id::NESTED_TYPE,
                capacity: 0,
                string_capacity: 0,
                nested_type_name: "geometry_msgs/msg/Vector3".to_string()
            }
        );
    }

    #[test]
    fn build_dag_closes_over_nested_types_via_resolver() {
        // Top: a message with one nested `Inner` field + a scalar.
        let top = Message {
            fields: vec![
                field(
                    "inner",
                    Ast::NamespacedType {
                        package: Some("pkg".to_string()),
                        name: "Inner".to_string(),
                    },
                ),
                field("n", Ast::Primitive(PrimitiveType::UInt32)),
            ],
            constants: vec![],
        };
        // Inner: a leaf message (one field, no further nesting).
        let inner = Message {
            fields: vec![field("x", Ast::Primitive(PrimitiveType::Float64))],
            constants: vec![],
        };
        let resolve = |fqn: &str| (fqn == "pkg/msg/Inner").then(|| inner.clone());

        let desc = build_type_description("pkg/msg/Top", &top, resolve).unwrap();
        // Inner is in referenced_type_descriptions; Top's `inner` field is NESTED.
        assert_eq!(desc.referenced_type_descriptions.len(), 1);
        assert_eq!(
            desc.referenced_type_descriptions[0].type_name,
            "pkg/msg/Inner"
        );
        assert_eq!(
            desc.type_description.fields[0].ty.type_id,
            type_id::NESTED_TYPE
        );
        assert_eq!(
            desc.type_description.fields[0].ty.nested_type_name,
            "pkg/msg/Inner"
        );
        // The canonical JSON names both types + is deterministic.
        let json = to_hashable_json(&desc);
        assert!(
            json.contains("pkg/msg/Top") && json.contains("pkg/msg/Inner"),
            "{json}"
        );
        assert!(rihs01(&desc).starts_with("RIHS01_"));
    }

    /// End-to-end against a LIVE Jazzy reference: `std_msgs/msg/Header`
    /// (nested `builtin_interfaces/msg/Time` + a `string frame_id`). Both the
    /// Header hash and the referenced Time hash are the real values from
    /// `/opt/ros/jazzy/share/{std_msgs,builtin_interfaces}/msg/*.json`
    /// (phase-304 W1b). Confirms the DAG closure + NESTED_TYPE + STRING mapping.
    #[test]
    fn header_with_nested_time_matches_live_jazzy() {
        let time = Message {
            fields: vec![
                field("sec", Ast::Primitive(PrimitiveType::Int32)),
                field("nanosec", Ast::Primitive(PrimitiveType::UInt32)),
            ],
            constants: vec![],
        };
        let header = Message {
            fields: vec![
                field(
                    "stamp",
                    Ast::NamespacedType {
                        package: Some("builtin_interfaces".to_string()),
                        name: "Time".to_string(),
                    },
                ),
                field("frame_id", Ast::String),
            ],
            constants: vec![],
        };
        let resolve = |fqn: &str| (fqn == "builtin_interfaces/msg/Time").then(|| time.clone());

        // The referenced Time on its own hashes to Jazzy's Time hash.
        let time_desc =
            build_type_description("builtin_interfaces/msg/Time", &time, |_| None).unwrap();
        assert_eq!(
            rihs01(&time_desc),
            "RIHS01_b106235e25a4c5ed35098aa0a61a3ee9c9b18d197f398b0e4206cea9acf9c197"
        );
        // Header (Time in referenced) hashes to Jazzy's Header hash.
        let header_desc = build_type_description("std_msgs/msg/Header", &header, resolve).unwrap();
        assert_eq!(
            rihs01(&header_desc),
            "RIHS01_f49fb3ae2cf070f793645ff749683ac6b06203e41c891e17701b1cb597ce6a01"
        );
    }

    // GitHub #7350 -- the E2E companion type, `std_msgs/msg/UInt8MultiArray`
    // (nested `MultiArrayLayout` -> `MultiArrayDimension[]`), built from its
    // `.msg` definitions. The runtime states this hash as a constant
    // (`nros_rmw::companion::TYPE_HASH_RIHS01`, which carries no codegen); both
    // are pinned to the committed Jazzy edition snapshot, so the constant is
    // the computed hash and not a second spelling of it.
    #[test]
    fn uint8_multi_array_matches_jazzy_snapshot() {
        let dimension = Message {
            fields: vec![
                field("label", Ast::String),
                field("size", Ast::Primitive(PrimitiveType::UInt32)),
                field("stride", Ast::Primitive(PrimitiveType::UInt32)),
            ],
            constants: vec![],
        };
        let layout = Message {
            fields: vec![
                field(
                    "dim",
                    Ast::Sequence {
                        element_type: Box::new(Ast::NamespacedType {
                            package: None,
                            name: "MultiArrayDimension".to_string(),
                        }),
                    },
                ),
                field("data_offset", Ast::Primitive(PrimitiveType::UInt32)),
            ],
            constants: vec![],
        };
        let array = Message {
            fields: vec![
                field(
                    "layout",
                    Ast::NamespacedType {
                        package: None,
                        name: "MultiArrayLayout".to_string(),
                    },
                ),
                field(
                    "data",
                    Ast::Sequence {
                        element_type: Box::new(Ast::Primitive(PrimitiveType::UInt8)),
                    },
                ),
            ],
            constants: vec![],
        };
        let resolve = |fqn: &str| match fqn {
            "std_msgs/msg/MultiArrayLayout" => Some(layout.clone()),
            "std_msgs/msg/MultiArrayDimension" => Some(dimension.clone()),
            _ => None,
        };
        let desc = build_type_description("std_msgs/msg/UInt8MultiArray", &array, resolve).unwrap();

        let snapshot = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/reference/editions/jazzy/interfaces/std_msgs/expected.toml"
        ))
        .expect("the committed Jazzy std_msgs snapshot");
        let row = format!(
            "[type.\"msg/UInt8MultiArray\"]\nrihs01 = \"{}\"\n",
            rihs01(&desc)
        );
        assert!(
            snapshot.contains(&row),
            "the snapshot does not state {row:?} for UInt8MultiArray"
        );
    }

    // Issue 1913 — the two standard action endpoints. Goldens are Jazzy's
    // shipped `action_msgs/{srv/CancelGoal,msg/GoalStatusArray}.json`.
    #[test]
    fn action_msgs_cancel_and_status_match_jazzy() {
        assert_eq!(
            cancel_goal_service_hash().unwrap(),
            "RIHS01_573d8b0a534451d7bc2ac8c5ffde8ac14b8593b7001175d0cd6516dcbeb8689a"
        );
        assert_eq!(
            goal_status_array_hash().unwrap(),
            "RIHS01_6c1684b00f177d37438febe6e709fc4e2b0d4248dca4854946f9ed8b30cda83e"
        );
    }

    // Issue 1893 — a `.msg` `char` hashes as rosidl's `uint8`. Golden is the
    // hash a live Jazzy (`ros-jazzy-rosidl-*`, 2026-10) reported for
    // `px4_msgs/msg/DebugKeyValue` built from the pinned PX4 tree's `.msg`
    // (`ros2 topic info -v`); the old CHAR (13) mapping gave
    // RIHS01_9f784632…, which no ROS 2 peer computes.
    #[test]
    fn msg_char_hashes_as_uint8_like_rosidl() {
        use rosidl_parser::ast::FieldType as Ast;
        let field = |n: &str, t: Ast| mk_field(n, t);
        let msg = synth_msg(vec![
            field("timestamp", Ast::Primitive(PrimitiveType::UInt64)),
            field(
                "key",
                Ast::Array {
                    element_type: Box::new(Ast::Primitive(PrimitiveType::Char)),
                    size: 10,
                },
            ),
            field("value", Ast::Primitive(PrimitiveType::Float32)),
        ]);
        let desc = build_type_description("px4_msgs/msg/DebugKeyValue", &msg, |_| None).unwrap();
        assert_eq!(
            rihs01(&desc),
            "RIHS01_e89a9760f505a9dfed23a149d7eed32d03f8dd4fdd90e3ba2ae385e4f77d3e63"
        );
        // A scalar `char` too: Jazzy's shipped `std_msgs/msg/Char.json`.
        let scalar = synth_msg(vec![field("data", Ast::Primitive(PrimitiveType::Char))]);
        let desc = build_type_description("std_msgs/msg/Char", &scalar, |_| None).unwrap();
        assert_eq!(
            rihs01(&desc),
            "RIHS01_3ad2d04dd29ba19d04b16659afa3ccaedd691914b02a64e82e252f2fa6a586a9"
        );
    }

    // --- W1c: service `_Event` synthesis (SetBool golden, live Jazzy) ---

    /// `std_srvs/srv/SetBool`: Request = `bool data`; Response = `bool success` +
    /// `string message`. All five DAG hashes (service, Request, Response, Event,
    /// ServiceEventInfo) must match the captured Jazzy values byte-for-byte.
    #[test]
    fn setbool_service_reproduces_live_jazzy_hashes() {
        let request = Message {
            fields: vec![field("data", Ast::Primitive(PrimitiveType::Bool))],
            constants: vec![],
        };
        let response = Message {
            fields: vec![
                field("success", Ast::Primitive(PrimitiveType::Bool)),
                field("message", Ast::String),
            ],
            constants: vec![],
        };
        let no_extra = |_: &str| None;

        // The service itself (3 NESTED members + the whole _Event DAG).
        let svc =
            build_service_type_description("std_srvs", "SetBool", &request, &response, no_extra)
                .unwrap();
        assert_eq!(
            rihs01(&svc),
            "RIHS01_abe9e4bb6b41b40e6789712c00ec8871923e089af3f667a79992a428cff2da0a"
        );

        // Request / Response standalone.
        let req =
            service_member_type_description("std_srvs", "SetBool", "_Request", &request, no_extra)
                .unwrap();
        assert_eq!(
            rihs01(&req),
            "RIHS01_c62fbb99d94e1b25e8ef9e109f9581956bb1b3361a45a4e5810c36a90d29932e"
        );
        let resp = service_member_type_description(
            "std_srvs",
            "SetBool",
            "_Response",
            &response,
            no_extra,
        )
        .unwrap();
        assert_eq!(
            rihs01(&resp),
            "RIHS01_d0814e7f7b4880ab77e9c57426c7aa1562ab69f11eef8e2e968812f9cbd0b059"
        );

        // The synthesized _Event (its own top-level hash).
        let event_msg = service_event_msg(
            "std_srvs/srv/SetBool_Request",
            "std_srvs/srv/SetBool_Response",
        );
        let event = build_type_description(
            "std_srvs/srv/SetBool_Event",
            &event_msg,
            with_builtins(&|fqn: &str| match fqn {
                "std_srvs/srv/SetBool_Request" => Some(request.clone()),
                "std_srvs/srv/SetBool_Response" => Some(response.clone()),
                _ => None,
            }),
        )
        .unwrap();
        assert_eq!(
            rihs01(&event),
            "RIHS01_3c4c20015afb4303eafd347b1d6a786f171a89c814726961a9593ef10df878cf"
        );
    }

    /// The embedded `service_msgs/msg/ServiceEventInfo` constant must itself hash
    /// to the live Jazzy value (proves the char[16]→uint8[16] mapping + field
    /// order). A drift here breaks every service hash.
    #[test]
    fn embedded_service_event_info_matches_live_jazzy() {
        let sei = build_type_description(
            "service_msgs/msg/ServiceEventInfo",
            &service_event_info_msg(),
            |fqn: &str| (fqn == "builtin_interfaces/msg/Time").then(builtin_time_msg),
        )
        .unwrap();
        assert_eq!(
            rihs01(&sei),
            "RIHS01_41bcbbe07a75c9b52bc96bfd5c24d7f0fc0a08c0cb7921b3373c5732345a6f45"
        );
    }

    // --- W1c: action synthesis (LookupTransform golden, live Jazzy) ---

    /// An empty message hashes WITH the `structure_needs_at_least_one_member`
    /// placeholder — `tf2_msgs/action/LookupTransform_Feedback` is empty.
    #[test]
    fn empty_message_placeholder_matches_live_jazzy_feedback() {
        let empty = Message {
            fields: vec![],
            constants: vec![],
        };
        let desc =
            build_type_description("tf2_msgs/action/LookupTransform_Feedback", &empty, |_| None)
                .unwrap();
        assert_eq!(
            rihs01(&desc),
            "RIHS01_2da0b02f990f04404ab8c98a2a68cf5bbc773ae747f96911f2d55499cfb51542"
        );
    }

    /// The full `tf2_msgs/action/LookupTransform` DAG (six members + two nested
    /// service triads + the geometry/tf2 user closure) must hash to the live
    /// Jazzy value byte-for-byte.
    #[test]
    fn lookup_transform_action_reproduces_live_jazzy_hash() {
        let prim = |p| Ast::Primitive(p);
        let nested = |pkg: &str, name: &str| Ast::NamespacedType {
            package: Some(pkg.to_string()),
            name: name.to_string(),
        };
        let m = |fields: Vec<Field>| Message {
            fields,
            constants: vec![],
        };

        // User goal/result/feedback (from the .action file).
        let goal = m(vec![
            field("target_frame", Ast::String),
            field("source_frame", Ast::String),
            field("source_time", nested("builtin_interfaces", "Time")),
            field("timeout", nested("builtin_interfaces", "Duration")),
            field("target_time", nested("builtin_interfaces", "Time")),
            field("fixed_frame", Ast::String),
            field("advanced", prim(PrimitiveType::Bool)),
        ]);
        let result = m(vec![
            field("transform", nested("geometry_msgs", "TransformStamped")),
            field("error", nested("tf2_msgs", "TF2Error")),
        ]);
        let feedback = m(vec![]); // empty

        // The user type closure the resolver must serve (Time/UUID/ServiceEventInfo
        // are embedded by the engine).
        let duration = m(vec![
            field("sec", prim(PrimitiveType::Int32)),
            field("nanosec", prim(PrimitiveType::UInt32)),
        ]);
        let vector3 = m(vec![
            field("x", prim(PrimitiveType::Float64)),
            field("y", prim(PrimitiveType::Float64)),
            field("z", prim(PrimitiveType::Float64)),
        ]);
        let quat = m(vec![
            field("x", prim(PrimitiveType::Float64)),
            field("y", prim(PrimitiveType::Float64)),
            field("z", prim(PrimitiveType::Float64)),
            field("w", prim(PrimitiveType::Float64)),
        ]);
        let transform = m(vec![
            field("translation", nested("geometry_msgs", "Vector3")),
            field("rotation", nested("geometry_msgs", "Quaternion")),
        ]);
        let header = m(vec![
            field("stamp", nested("builtin_interfaces", "Time")),
            field("frame_id", Ast::String),
        ]);
        let transform_stamped = m(vec![
            field("header", nested("std_msgs", "Header")),
            field("child_frame_id", Ast::String),
            field("transform", nested("geometry_msgs", "Transform")),
        ]);
        let tf2error = m(vec![
            field("error", prim(PrimitiveType::UInt8)),
            field("error_string", Ast::String),
        ]);
        let resolve = move |fqn: &str| -> Option<Message> {
            Some(match fqn {
                "builtin_interfaces/msg/Duration" => duration.clone(),
                "geometry_msgs/msg/Vector3" => vector3.clone(),
                "geometry_msgs/msg/Quaternion" => quat.clone(),
                "geometry_msgs/msg/Transform" => transform.clone(),
                "geometry_msgs/msg/TransformStamped" => transform_stamped.clone(),
                "std_msgs/msg/Header" => header.clone(),
                "tf2_msgs/msg/TF2Error" => tf2error.clone(),
                _ => return None,
            })
        };

        // The action itself.
        let desc = build_action_type_description(
            "tf2_msgs",
            "LookupTransform",
            &goal,
            &result,
            &feedback,
            &resolve,
        )
        .unwrap();
        assert_eq!(
            rihs01(&desc),
            "RIHS01_0b8adf6bc0b5958879e3265b41a457e03558fe523890a81252c70eba97a82c5d"
        );

        // All nine emitted hashes match live Jazzy byte-for-byte.
        let h = action_type_hashes(
            "tf2_msgs",
            "LookupTransform",
            &goal,
            &result,
            &feedback,
            &resolve,
        )
        .unwrap();
        assert_eq!(
            h.goal,
            "RIHS01_815efc294ad17c813c6043cdde781ff55810d49da02ed07f9237dcd20e88d498"
        );
        assert_eq!(
            h.result,
            "RIHS01_061d4423af5352ff5314c8effef8faab133991a78f1b2bcd1fecabad80871225"
        );
        assert_eq!(
            h.feedback,
            "RIHS01_2da0b02f990f04404ab8c98a2a68cf5bbc773ae747f96911f2d55499cfb51542"
        );
        assert_eq!(
            h.send_goal_request,
            "RIHS01_eb1312eb7aab35e35c71bb87c2ba3a94747c5a6544ea32bb2b32b0f75775b8ca"
        );
        assert_eq!(
            h.send_goal_response,
            "RIHS01_c1ada93304793c08813657255e7bde2e40e2114aa634b702c3f8d4b72ae098bc"
        );
        assert_eq!(
            h.get_result_request,
            "RIHS01_148f9bdc01f98922d6fb2072cb64468b89c57c7825d9d83b932c183deaa4697d"
        );
        assert_eq!(
            h.get_result_response,
            "RIHS01_954de3efc36b164c4d21116abdbdcc52746e454fd9c169b55d9cfd89e83d299d"
        );
        assert_eq!(
            h.feedback_message,
            "RIHS01_10cb89922dcb103e95c185d43e8a5efa3d38db996f733151a2f3e2ac133f4839"
        );
        assert_eq!(
            h.action,
            "RIHS01_0b8adf6bc0b5958879e3265b41a457e03558fe523890a81252c70eba97a82c5d"
        );
        // Issue #0292 — the two SERVICE hashes rmw_zenoh puts in the send_goal /
        // get_result keyexprs. Byte-for-byte vs live Jazzy (the interface corpus, tf2_msgs).
        assert_eq!(
            h.send_goal_service,
            "RIHS01_4646ff5706c86b04d0a1098d329951a9731a7517e16702905de6073cc72c8530"
        );
        assert_eq!(
            h.get_result_service,
            "RIHS01_3cd1715751899e3167b5aec3e4ac194f7da9e8493a77285f9f6a4c914f5e8b24"
        );
    }

    #[test]
    fn build_dag_errors_loud_on_unresolvable_nested_type() {
        let top = Message {
            fields: vec![field(
                "inner",
                Ast::NamespacedType {
                    package: Some("pkg".to_string()),
                    name: "Missing".to_string(),
                },
            )],
            constants: vec![],
        };
        let err = build_type_description("pkg/msg/Top", &top, |_| None).unwrap_err();
        assert!(err.contains("cannot resolve nested type"), "got: {err}");
    }
}
