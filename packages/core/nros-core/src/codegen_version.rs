// RFC-0090 / phase-429 — the codegen version, the one token that says whether
// generated code and this runtime can work together.
//
// NO `//!` INNER DOC COMMENTS IN THIS FILE, ON PURPOSE. It is `include!`d
// verbatim by `nros-build-helpers`, and an inner doc comment inside an
// `include!` expansion is a hard error (E0753). The module docs live on the
// `pub mod` in `lib.rs`. Keep this file a dependency-free set of `const`s and
// `const fn`s: anything else breaks the include.
//
// THE NUMBERS LIVE IN `codegen_version.range`, beside this file: one line,
// exactly `<min> <max>`. Rust reads it here, at compile time, through
// `include_str!` and the `const fn` [`parse_range`]; everything that cannot
// compile Rust (cmake, the release workflows, the Python gates, the CLI's guard
// reading a CONSUMER's tree) reads that file and splits it on whitespace --
// nothing parses this `.rs` as text (issue 3148). `include_str!` resolves
// relative to THIS file even through an `include!`, and cargo records it in the
// depfile, so an edit to the range rebuilds every includer.
//
// THREE RUST READERS, THREE REASONS -- do not "unify" them:
//
//   * `nros-core` itself, directly.
//   * `nros-build-helpers` (defines the runtime anchors) and `rosidl-codegen`
//     (stamps the emitted artifacts), both by `include!`. Neither can afford a
//     `nros-core` dependency edge for a pair of `const`s: the first is host-only
//     and appears in every tracked leaf lockfile, and the second lives in the
//     separate `packages/cli` workspace, so the edge would add rows to its
//     lockfile too. `include!` costs nothing in the graph.
//   * the CLI's guard, which reads a consumer tree's `codegen_version.range` at
//     run time with the same [`parse_range`] (through `rosidl-codegen`).

/// The accepted range as `(min, max)`, read out of the text of a
/// `codegen_version.range` file, or `None` when it is malformed.
///
/// Well-formed is exactly two unsigned decimal integers that fit a `u32`,
/// separated and optionally surrounded by ASCII spaces, tabs, carriage returns
/// and newlines (so a CRLF checkout and a trailing newline both read), with
/// `min <= max`. Anything else -- empty, one number, three, a sign, a letter, an
/// empty range -- is `None`, and every reader REFUSES on it: the file is this
/// tree's own declaration, so a malformed one is a defect, not an absence.
#[must_use]
pub const fn parse_range(text: &str) -> Option<(u32, u32)> {
    let b = text.as_bytes();
    let mut vals = [0u32; 2];
    let mut count = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
            i += 1;
            continue;
        }
        if count == 2 {
            return None;
        }
        let mut v: u32 = 0;
        while i < b.len() && !(b[i] == b' ' || b[i] == b'\t' || b[i] == b'\r' || b[i] == b'\n') {
            let d = b[i];
            if !d.is_ascii_digit() {
                return None;
            }
            v = match v.checked_mul(10) {
                Some(x) => match x.checked_add((d - b'0') as u32) {
                    Some(y) => y,
                    None => return None,
                },
                None => return None,
            };
            i += 1;
        }
        vals[count] = v;
        count += 1;
    }
    if count != 2 || vals[0] > vals[1] {
        return None;
    }
    Some((vals[0], vals[1]))
}

/// `codegen_version.range`, parsed at compile time. A malformed file is a
/// compile error here, in every crate that includes this file.
const CODEGEN_RANGE: (u32, u32) = match parse_range(include_str!("codegen_version.range")) {
    Some(r) => r,
    None => panic!(
        "codegen_version.range must hold exactly `<min> <max>`, two integers with min <= max"
    ),
};

/// The codegen version this runtime emits and accepts: the SECOND number in
/// `codegen_version.range`, which is where it is edited.
///
/// **Bump this deliberately** when the interface between generated code and the
/// runtime changes: a trait signature generated code implements, a symbol it
/// defines, a layout rule it obeys. Do NOT bump it for a cosmetic template
/// edit — that moves the fingerprint, which is a different question (see the
/// module docs).
///
/// Bumping invalidates every generated tree. That is affordable here because
/// `generated/` is never committed (CLAUDE.md), so regeneration is always
/// available — and it is exactly why the value must not move on cosmetics.
///
/// Gated by `check-codegen-version-surface`, which fails when the surface
/// generated code names changes and this constant does not.
pub const NROS_CODEGEN_VERSION: u32 = CODEGEN_RANGE.1;

/// The oldest codegen version this runtime still accepts: the FIRST number in
/// `codegen_version.range`, which is where it is edited.
///
/// Equal to [`NROS_CODEGEN_VERSION`] at introduction: no window, because
/// `generated/` is never committed and regeneration is therefore always
/// available. Raise the floor only when a real migration needs one, and lower
/// it never.
///
/// Held at 1 while [`NROS_CODEGEN_VERSION`] moved to 2. That surface move is
/// ADDITIVE plus one relocation, so a tree generated against version 1 still
/// runs: the C additions are new entry points, the two C++ changes add
/// `size()`/`empty()` and `std::string` interop to `FixedString`/`HeapString`,
/// and the four `rcl_ret_t` declarations that left `action.h` / `client.h` /
/// `parameter.h` / `service.h` were CONSOLIDATED into `nros_generated.h`, which
/// all four still reach through `rclc/types.h` — the headers say so in a
/// comment, and keeping that include is what makes `#include <rclc/action.h>`
/// continue to compile. Nothing a version-1 tree names was withdrawn, so this
/// is the window the doc above describes rather than a migration.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 3. That
/// move is one ADDED runtime entry point, `rclc_cdr_align`, which the
/// header-only `rclc_cdr_borrow_le_slice_*` now call so an 8-byte borrowed
/// sequence starts on its stream boundary. A version-2 tree names nothing that
/// was withdrawn: it compiles against the corrected `rclc/detail/view.h` and picks the
/// fix up for free, because the view helpers are `static inline` in the header
/// rather than symbols the generated code defines.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 4. That move
/// is a SPELLING change and nothing else: `nros::bind_subscription_sized` — the
/// one demanded C++ signature that names the node type — now writes its
/// parameter `::rclcpp::Node&` where it wrote `Node&`, because the class moved
/// to `rclcpp::` and `nros::Node` became a deprecated alias for it. The two
/// spellings are ONE TYPE (`std::is_same<rclcpp::Node, nros::Node>` is asserted
/// by `tests/compile/one_node_type.cpp`), so a version-3 tree — which declares
/// its node `static ::nros::Node __nros_node_0;` — still compiles and still
/// links, with a deprecation warning naming its replacement. Nothing it names
/// was withdrawn, which is the window the doc above describes.
///
/// The version moves anyway because the gate is fail-closed on the TEXT of a
/// demanded declaration and should stay that way: it cannot know that two
/// spellings are one type, and a gate that tried to would be one that misses a
/// real rename.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 5. That
/// move is ADDITIVE and, in most of its entries, is not a change to the runtime
/// at all: the rclc preset constructors landed as `static inline` forwarders in
/// `<nros/{publisher,subscription,service,client,action}.h>`, and naming a type
/// inside one of those headers is what puts a `c|type|<header>|<name>` row in
/// the extracted surface — `rclc_message_type_t`, `rcl_node_t`,
/// `rclc_service_type_t` and `rclc_action_type_t` were already declared in
/// `nros_generated.h` and still are, reached the same way. The one genuinely
/// new declaration a demanded name resolves to is
/// `rclc_service_init_with_qos`, which is an entry point that already existed
/// and is now also visible from `<rclc/service.h>`. Nothing a version-4 tree
/// names was withdrawn, so this is the window the doc above describes rather
/// than a migration.
///
/// The version moves anyway for the reason the version-4 paragraph gives: the
/// gate is fail-closed on the TEXT of a demanded declaration and should stay
/// that way. A gate that tried to decide which additions are "really" runtime
/// changes is one that misses a real withdrawal.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 6. That
/// move is a WITHDRAWAL, and it is the first one — `nros_core::action` stopped
/// re-exporting `ActionServer` and `ActionClient`, two "type-level marker"
/// structs. A version-5 tree still runs, because no generated tree has ever
/// named them: measured before the deletion, they had ZERO references anywhere
/// in this repository, and they were UNREACHABLE through the `nros` facade at
/// all, which re-exports `nros_node`'s live `ActionServer` / `ActionClient`
/// under exactly those spellings. So the floor stays where it is. The gate is
/// fail-closed on the extracted surface and cannot know which names nothing
/// reached, which is the property that makes it worth keeping.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 7.
/// ADDITIVE on the surface generated code names, plus one APPEND to a struct
/// nothing generated declares. The additions are six new C entry points
/// (`nros_{publisher,subscription}_get_actual_qos` and the four service /
/// client halves) and two enumerators on each of the four ~~`nros_qos_*_t`~~
/// enums (`UNKNOWN`, and `SYSTEM_DEFAULT` on three of them), appended so every
/// existing discriminant keeps its value. The append is `_executor` on
/// `rcl_subscription_t`, placed after `_opaque` so every existing field
/// offset is unchanged — it grows the struct, which is why this is a surface
/// move at all, and a version-6 tree that only names the struct by pointer is
/// unaffected. Nothing was withdrawn, so the floor stays where it is.
///
/// The gate reports the move as two CHANGED types rather than as the four
/// added prototypes, because a `const struct rcl_service_t *` parameter is a
/// tagged reference and keys on the same `c|type|<header>|<name>` row as the
/// struct itself. That is the gate being fail-closed on text, which is the
/// property the version-4 paragraph above argues for keeping.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 8. ADDITIVE,
/// and the first move that adds a TRAIT generated code implements — which is
/// the trigger the doc above names first. `nros_core::SecNanosecMsg` is the
/// Rust stand-in for the C++ `template <typename TimeMsgT> Time::to_msg`: Rust
/// has no structural bound for "has `sec` and `nanosec`", so
/// `rosidl-codegen` emits `impl nros_core::SecNanosecMsg for <Msg>` for every
/// generated message with that exact field set, and
/// `nros_core::Time::to_ros_msg()` returns through it. The surface moved by two
/// rows, both additions: the trait, and the `pub use time::` re-export that
/// publishes it.
///
/// A version-7 tree still runs: it names nothing that was withdrawn, and the
/// impl is something a NEWER tree emits rather than something an older one is
/// missing. What an older tree loses is only the conversion itself —
/// `t.to_ros_msg()` into one of ITS types will not resolve until it is
/// regenerated, which is a compile error at the call site on the day someone
/// writes the call, not a silent mismatch. So the floor stays where it is.
///
/// Still 2 while [`NROS_CODEGEN_VERSION`] moved to 9. ADDITIVE:
/// `nros_serdes::schema::EMPTY_STRUCT_MEMBER`, the name of rosidl's
/// `uint8 structure_needs_at_least_one_member`, which a version-9 tree names as
/// the schema of every empty message and whose byte it writes. A version-8 tree
/// still compiles and runs against this runtime: it names nothing that was
/// withdrawn. What it keeps is the empty-message defect version 9 fixes for a
/// regenerated tree, and only for ITS OWN empty messages: they still go out
/// with no byte (which every stock RMW refuses) and still have no Cyclone
/// descriptor (`BuildError::EmptySchema`, which says to regenerate). That is
/// the behaviour the tree already had, not a new mismatch the runtime
/// introduces, so the floor stays where it is.
///
/// RAISED to 10 when [`NROS_CODEGEN_VERSION`] moved to 10, and
/// this is the first move that needs it. The C++ user API left `nros::` for
/// `rclcpp::`, and `nros::` was deleted rather than kept as an alias, so every
/// name a version-9 C++ tree spells — `nros::FixedString<N>`,
/// `nros::FixedSequence<T, N>`, `nros::HeapString`, `nros::HeapSequence<T>`,
/// `nros::Span<T>` / `LeSpan<T>` / `StringView`, `nros::bind_subscription_sized`
/// and `nros::detail::size_bound_dependent_false` — is WITHDRAWN. A version-9
/// C++ tree does not compile against this runtime, so accepting it would
/// replace the version mismatch this constant reports with a wall of
/// unresolved-name errors. Rust and C trees are unaffected by the move, but the
/// version is one number for all three, so they regenerate too.
///
/// Still 10 while [`NROS_CODEGEN_VERSION`] moved to 11. The
/// surface the gate saw move is `subscription.h`'s `static inline`
/// `rclc_subscription_init_best_effort`, whose body forwards to
/// `rclc_subscription_init_with_qos` and lost the two `NULL`s that function no
/// longer takes. Generated C does not call either: a message header's typed
/// registration was ~~`rclc_executor_add_subscription_typed_sized`~~, whose
/// signature is unchanged, and it passes `struct rcl_subscription_t *`, whose
/// layout shrank but which generated code never dereferences. A version-10
/// tree therefore still compiles and runs.
///
/// RAISED to 12 when [`NROS_CODEGEN_VERSION`] moved to 12. A
/// generated C service header's `<Srv>_service_init` called
/// `rclc_service_init_with_qos` with the trampoline and handler in two
/// positions that function no longer has, because the executor arena owns a
/// dispatched server's callback and the struct keeps none. The binding moved
/// to a new generated `<Srv>_executor_add_service` over
/// `rclc_executor_add_service_raw`. A version-10 or -11 C tree with a service
/// therefore does not compile against this runtime, so it is refused by
/// version rather than by a wall of argument-count errors.
///
/// RAISED to 13 with [`NROS_CODEGEN_VERSION`]. The C API dropped `nros_`: every
/// function, type and constant generated C names took its upstream spelling or
/// `rclc_` (`docs/reference/c-api-rename-map.tsv`), with no forwarders. A
/// version-12 C tree calls names this runtime no longer defines, so it is
/// refused by version rather than by a wall of undeclared identifiers. Rust and
/// C++ trees are unaffected, but the version is one number for all three.
///
/// RAISED to 14 with [`NROS_CODEGEN_VERSION`]: messages take rosidl's C names
/// AND its member shape, and `ROSIDL_GET_*_TYPE_SUPPORT` is adopted as a
/// pass-through. Generated C
/// messages take rosidl's names (`std_msgs__msg__String` in
/// `<std_msgs/msg/string.h>`) and member shape (`rosidl_runtime_c__String`,
/// `__Sequence`, wired by a generated `__Storage` + `__init_in`); the type
/// descriptors `rclc_message_type_t` / `rclc_service_type_t` /
/// `rclc_action_type_t` gained codec slots and the generated
/// `<pkg>__<sub>__<Name>__nros_type` fills them; the typed helpers
/// (`<Msg>_publish`, `<Msg>_executor_add_subscription*`, `_subscribe*`) and
/// ~~`rclc_executor_add_subscription_typed{,_sized}`~~ retired for `rcl_publish`
/// and rclc's six-argument `rclc_executor_add_subscription_with_context`. A
/// version-13 C tree names a descriptor layout and entry points this runtime
/// no longer has, so it is refused by version. Rust and C++ trees are
/// unaffected, but the version is one number for all three.
///
/// Still 14 while [`NROS_CODEGEN_VERSION`] moved to 15. Generated `RosMessage`
/// impls now state `MAX_SERIALIZED_BOUND`, the type's size bound, so a typed
/// subscription is sized from its type on every backend. The trait const is
/// DEFAULTED (`None`), so a version-14 tree still compiles against this runtime
/// and only keeps the image-wide receive size it had. Nothing it names is gone,
/// so it is accepted.
///
/// Was 14 while [`NROS_CODEGEN_VERSION`] moved to 16. Generated
/// actions now carry the hash each of their five endpoints is keyed on: Rust
/// impls state `RosAction::{CANCEL_GOAL_SERVICE,STATUS_MESSAGE}_HASH`, the C
/// descriptor `rclc_action_type_t` gained a trailing `endpoint_hashes`, and C++
/// action types gained five `<Endpoint>_HASH` members. All three are ADDITIVE
/// on the runtime side: the Rust consts default to `ACTION_HASH`, an older C
/// designated initializer leaves the trailing member NULL (read as "use
/// `type_hash`"), and `rclcpp::detail::action_endpoint_hashes<A>()` detects the
/// C++ members. So an older tree still compiles and runs with the single hash
/// it always had, and is accepted; a NEW tree names a member an older runtime
/// lacks, which is what the bump refuses.
///
/// 17 with [`NROS_CODEGEN_VERSION`]: the C API's headers moved
/// from `nros/` into `rclc/` (`<rclc/types.h>`, `<rclc/detail/cdr.h>`,
/// `<rclc/detail/view.h>`, ...), with no forwarding headers left behind. A
/// version-16 C tree includes `<nros/types.h>`, which this runtime no longer
/// ships, so it cannot compile and is refused by version instead. Rust and C++
/// trees are unaffected, but the version is one number for all three.
///
/// 18 with [`NROS_CODEGEN_VERSION`]: the same move for C++. The
/// nros-cpp headers left `nros/` for `rclcpp/`, `rclcpp/detail/`,
/// `rclcpp_action/` and `rclcpp_lifecycle/`, again with no forwarding headers.
/// A version-17 C++ tree includes `<nros/heap_string.hpp>`, which this runtime
/// no longer ships, so it is refused by version rather than failing to compile.
///
/// 19, MIN unchanged: a generated C++ message has rosidl's
/// `operator==`, through the new `<rclcpp/detail/message_equality.hpp>`, and
/// `rclcpp::FixedSequence` gained `resize`. A version-18 tree still compiles
/// against this runtime, since nothing it names moved; a version-19 tree
/// includes a header an 18 runtime does not ship, which is what the bump says.
///
/// 20, MIN unchanged: `GoalId`, `GoalStatus` and
/// `CancelReturnCode` took rclrs's names (`GoalUuid`, `GoalStatusCode`,
/// `CancelResponseCode`), so the `Serialize`/`Deserialize` impls generated code
/// relies on are declared on the new names. The old names stay as
/// `#[deprecated]` type aliases of the same types, so a version-19 tree still
/// compiles and runs; a version-20 tree names types a 19 runtime does not have.
///
/// 21, MIN unchanged: a generated C action header emits rclc's
/// three user envelopes (`<Action>_SendGoal_Request`, `_GetResult_Response`,
/// `_FeedbackMessage`) and includes the new `<rclc/detail/uuid.h>` for the
/// goal id they carry, and every generated C struct is wrapped in a
/// `NROS_DEFINED_<name>` guard so that header and the generated
/// `unique_identifier_msgs` one can both define the UUID. A version-20 tree
/// still compiles: it includes neither the new header nor anything that does.
/// A version-21 tree includes a header a 20 runtime does not ship.
///
/// 22, MIN unchanged: an action's raw result bytes are the whole serialized
/// `GetResult_Response`, one CDR stream, as every ROS 2 peer encodes the
/// reply. A generated C action fills three new descriptor slots
/// (`get_result_response_serialize`, `_deserialize`, `_serialize_default`)
/// and a generated C++ result exports `ffi_serialize_response` /
/// `ffi_deserialize_response`. A tree below 22 still compiles and runs every
/// message and service; its ACTIONS are refused by name instead -- a C action
/// server at `rclc_executor_attach_action_server`, a C++ action template by a
/// `static_assert` -- both naming `nros configure`. MIN stays put because the
/// pinned `nros` release emits 21; it moves to 22, and the refusals go, once a
/// release emits 22.
///
/// 23, MIN unchanged: `rclcpp::FixedSequence` / `HeapSequence` answer
/// `std::vector`'s read API (`size()`, `empty()`, `at()`, `front()`, `back()`),
/// so the element count moved from a member named `size` to `size_`, at the
/// same offset. The C layout is unchanged and no generated C++ names the
/// member (the Rust mirror reads the count through its own field, by layout),
/// so every tree from 18 up still compiles and runs.
///
/// 24, MIN unchanged: a generated C++ message spells a
/// fixed-size array field `rclcpp::msg_array<T, N>` (rosidl's `std::array`,
/// same `T[N]` layout) and carries rosidl's builder; sequences gain
/// `emplace_back` / `reserve` and std::vector's member types. A tree from 18
/// to 23 spells the field `T name[N]`, and the runtime keeps the C-array
/// `msg_field_eq` overload its `operator==` needs, so it still compiles and
/// runs.
///
/// The range `[NROS_CODEGEN_VERSION_MIN, NROS_CODEGEN_VERSION]` is expressed to
/// C and C++ as a SET OF DEFINED SYMBOLS rather than as a comparison — see
/// `nros-build-helpers`' codegen-version anchor — so there is no range check on
/// that side that could itself be wrong.
pub const NROS_CODEGEN_VERSION_MIN: u32 = CODEGEN_RANGE.0;

/// Does `emitted` fall in the range this runtime accepts?
///
/// The ONE comparison. The CLI reaches it through `abi_guard`, which does not
/// re-spell the bounds; the runtime's Rust call site,
/// ~~`nros_node::codegen_version_check`~~, is gone.
#[must_use]
pub const fn accepts(emitted: u32) -> bool {
    emitted >= NROS_CODEGEN_VERSION_MIN && emitted <= NROS_CODEGEN_VERSION
}

// The accepted range must be non-empty, checked at COMPILE time because it is a
// property of two constants. A runtime test would be the wrong tool — and
// clippy says so (`assertions_on_constants`) in every crate that `include!`s
// this file, which is how it was found.
const _: () = assert!(
    NROS_CODEGEN_VERSION_MIN <= NROS_CODEGEN_VERSION,
    "the accepted codegen range is empty: nothing could ever be compatible"
);
