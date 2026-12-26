//! Proc macros for nros message type generation
//!
//! Provides `#[derive(RosMessage)]` and `#[derive(RosService)]` macros.

use proc_macro::TokenStream;
use quote::quote;
use syn::{DeriveInput, Fields, LitByteStr, LitStr, Path, parse_macro_input};

// Phase 212.N.9 — `nros::main!()` proc-macro family. Replaces today's
// Entry-pkg `build.rs + include!(concat!(env!("OUT_DIR"), "/run_plan.rs"))`
// shape with a one-line `main.rs`. See `main_macro.rs` for the impl.
/// phase-432 W2.4 — the Rust-entry parity gate: the shared corpus rendered by
/// THIS crate's `quote!` and compared against `nros codegen entry`'s committed
/// rendering of the same facts. Test-only; it reads files from the repo.
#[cfg(test)]
mod entry_parity;
mod main_macro;
mod source_metadata_sidecars;
#[cfg(test)]
mod test_scratch;

/// One-line `fn main()` for Entry pkgs:
///
/// ```ignore
/// nros::main!();                                          // single-node self-bringup
/// nros::main!(launch = "demo_bringup");                   // multi-node, default launch
/// nros::main!(launch = "demo_bringup:sim.launch.xml");    // multi-node, explicit file
/// nros::main!(
///     launch = "demo_bringup:sim.launch.xml",
///     args   = [("use_sim", "true")],
/// );
/// ```
///
/// Reads the board from the leaf's `system.toml` (`[image.<id>] board`), else
/// `[package.metadata.nros.entry] deploy = "<board>"`. The old explicit
/// `board = X` argument is RETIRED: it is a compile error naming
/// `[board.entry] type` in the board's `nros-board.toml`, a board's own
/// statement of its type. Consults the workspace pkg-index to resolve the
/// bringup pkg's launch file.
///
/// Emits `fn main()` that delegates to
/// `<Board as ::nros::__macro_support::nros_platform::BoardEntry>::run(...)`,
/// dispatching one `<pkg>::register(runtime)?;` call per
/// launch-XML `<node>` entry. See `docs/design/0024-multi-node-workspace-layout.md`
/// §11.6 for the design lock.
#[proc_macro]
pub fn main(input: TokenStream) -> TokenStream {
    main_macro::expand(input)
}

/// Sanitise a cargo package name into a C-identifier-safe symbol component.
///
/// Cargo allows `-` in package names; C identifiers don't. Each non
/// `[A-Za-z0-9_]` byte is replaced with `_` so the result is a valid
/// suffix for the per-pkg register symbol emitted by [`node!`].
///
/// Crate-private (proc-macro crates can't export non-macro items); the
/// `sanitize_tests` module exercises it directly.
fn sanitize_pkg_name_for_symbol(pkg: &str) -> String {
    let mut out = String::with_capacity(pkg.len());
    for c in pkg.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out
}

/// Derive macro for ROS message types
///
/// Generates `Serialize`, `Deserialize`, and `RosMessage` implementations.
///
/// # Attributes
///
/// - `#[ros(type_name = "...")]` - Full ROS type name (required)
/// - `#[ros(hash = "...")]` - RIHS type hash (required)
///
/// # Example
///
/// ```ignore
/// use nros_macros::RosMessage;
///
/// #[derive(RosMessage)]
/// #[ros(type_name = "std_msgs::msg::dds_::String_")]
/// #[ros(hash = "abc123...")]
/// pub struct StringMsg {
///     pub data: heapless::String<256>,
/// }
/// ```
#[proc_macro_derive(RosMessage, attributes(ros))]
pub fn derive_ros_message(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;
    let generics = &input.generics;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    // Extract attributes
    let mut type_name: Option<String> = None;
    let mut type_hash: Option<String> = None;

    for attr in &input.attrs {
        if attr.path().is_ident("ros") {
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("type_name") {
                    let value: LitStr = meta.value()?.parse()?;
                    type_name = Some(value.value());
                } else if meta.path.is_ident("hash") {
                    let value: LitStr = meta.value()?.parse()?;
                    type_hash = Some(value.value());
                }
                Ok(())
            });
        }
    }

    let type_name = type_name.unwrap_or_else(|| format!("{}::msg::dds_::{}_", "unknown", name));
    let type_hash = type_hash.unwrap_or_else(|| "0".repeat(64));

    // Get fields
    let fields = match &input.data {
        syn::Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            Fields::Unit => {
                // Unit struct (no fields)
                return generate_unit_struct_impl(
                    name,
                    &impl_generics,
                    &ty_generics,
                    where_clause,
                    &type_name,
                    &type_hash,
                );
            }
            _ => {
                return syn::Error::new_spanned(&input, "RosMessage only supports named fields")
                    .to_compile_error()
                    .into();
            }
        },
        _ => {
            return syn::Error::new_spanned(&input, "RosMessage can only be derived for structs")
                .to_compile_error()
                .into();
        }
    };

    // Generate serialize calls for each field
    let serialize_fields = fields.iter().map(|f| {
        let field_name = &f.ident;
        quote! {
            self.#field_name.serialize(writer)?;
        }
    });

    // Generate deserialize calls for each field
    let deserialize_fields = fields.iter().map(|f| {
        let field_name = &f.ident;
        quote! {
            #field_name: Deserialize::deserialize(reader)?,
        }
    });

    let expanded = quote! {
        impl #impl_generics nros_serdes::Serialize for #name #ty_generics #where_clause {
            fn serialize(&self, writer: &mut nros_serdes::CdrWriter) -> Result<(), nros_serdes::SerError> {
                use nros_serdes::Serialize;
                #(#serialize_fields)*
                Ok(())
            }
        }

        impl #impl_generics nros_serdes::Deserialize for #name #ty_generics #where_clause {
            fn deserialize(reader: &mut nros_serdes::CdrReader) -> Result<Self, nros_serdes::DeserError> {
                use nros_serdes::Deserialize;
                Ok(Self {
                    #(#deserialize_fields)*
                })
            }
        }

        impl #impl_generics nros_core::RosMessage for #name #ty_generics #where_clause {
            const TYPE_NAME: &'static str = #type_name;
            const TYPE_HASH: &'static str = #type_hash;
        }
    };

    TokenStream::from(expanded)
}

/// Export a Rust type implementing `nros::Node` as the package node.
///
/// `nros::node!()` is the canonical name (matches the rclcpp_components
/// / ROS 2 launch.xml `<node pkg=…>` convention).
///
/// # Emitted items
///
/// Per invocation the macro currently emits:
///
/// 1. `pub fn register(runtime: &mut RuntimeCtx<'_>) -> Result<(), RuntimeError>`
///    — the Entry-pkg-callable wrapper that registers the four typed
///    `register` / `init` / `dispatch` / `tick` trampolines with the
///    runtime by stable pkg name.
/// 2. `#[unsafe(no_mangle)] pub extern "C" fn
///    __nros_node_<pkg>_dispatch_strategy() -> u8` — the
///    ABI export of the Node's [`DispatchStrategy`] discriminant
///    (`<Type as Component>::DISPATCH as u8`). Read out-of-tree by
///    `nros check` and consumed from a separate compilation unit by the
///    RTIC dispatch task. `<pkg>` is the value of `CARGO_PKG_NAME`
///    after `sanitize_pkg_name_for_symbol` (hyphens → underscores).
///
/// [`DispatchStrategy`]: ../nros/enum.DispatchStrategy.html
///
/// # Example
///
/// ```ignore
/// struct Talker;
///
/// impl nros::Component for Talker {
///     const NAME: &'static str = "talker";
///
///     fn register(ctx: &mut nros::NodeContext<'_>) -> nros::NodeResult<()> {
///         use nros::DeclarativeNode;
///         // The same `nros::Node` a standalone program gets from
///         // `executor.create_node(name)`.
///         let mut node = ctx.create_node(nros::NodeOptions::new("talker"))?;
///         let _pub = node.create_publisher_for_topic::<std_msgs::msg::String>("chatter")?;
///         Ok(())
///     }
/// }
///
/// nros::node!(Talker);
/// ```
///
/// Invoke it at the crate root (`src/lib.rs`): the entry calls
/// `<package>::register`, so the function must be an item of the crate root.
/// An invocation inside a module is a compile error at that line; a
/// component defined in one is named by its path, `nros::node!(node::Talker);`.
#[proc_macro]
pub fn node(input: TokenStream) -> TokenStream {
    node_impl(input)
}

/// What `node!` was handed: the component's path, and whether the crate-root
/// rule is waived. Only nros's own unit tests waive it, through the hidden
/// leading `__nros_in_module,`: they stamp a probe component inside a test
/// module, and no entry ever calls it.
struct NodeInput {
    in_module: bool,
    node_ty: Path,
}

impl syn::parse::Parse for NodeInput {
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let in_module = input.peek(syn::Ident) && input.peek2(syn::Token![,]) && {
            let fork = input.fork();
            fork.parse::<syn::Ident>()? == "__nros_in_module"
        };
        if in_module {
            input.parse::<syn::Ident>()?;
            input.parse::<syn::Token![,]>()?;
        }
        Ok(Self {
            in_module,
            node_ty: input.parse()?,
        })
    }
}

fn node_impl(input: TokenStream) -> TokenStream {
    let NodeInput { in_module, node_ty } = parse_macro_input!(input as NodeInput);

    // GitHub #7654 -- the entry calls `<pkg>::register(runtime)`, so the
    // `register` emitted below must be an item of the crate root. Invoked in
    // a submodule it is `<pkg>::<module>::register`, which compiled here and
    // failed only in the entry, as "cannot find function `register`". A crate
    // root's `module_path!()` is the crate's name alone; a submodule's has a
    // `::`. Evaluated in every build, the crate's own tests included.
    let root_check = if in_module {
        quote! {}
    } else {
        quote! {
            const _: () = {
                let bytes = ::core::module_path!().as_bytes();
                let mut i = 0;
                while i + 1 < bytes.len() {
                    if bytes[i] == b':' && bytes[i + 1] == b':' {
                        // A literal: a const panic cannot format. The
                        // error's span is the invocation, naming its file.
                        ::core::panic!(
                            "`nros::node!` must be invoked at the crate root (`src/lib.rs`), \
                             but this invocation is inside a module: the entry calls \
                             `<package>::register`, which the macro defines where it is \
                             invoked. Move the line to `src/lib.rs`, naming the component by \
                             its path, e.g. `nros::node!(node::MyNode);`"
                        );
                    }
                    i += 1;
                }
            };
        }
    };

    // Phase 212.N.7 step-3.4 — the package-name string the emitted
    // `RuntimeError::NodeRegister` / `RuntimeError::ExecutorFull` carry (it
    // went to ~~`register_dispatch_slot_dyn`~~ too, once) is the sanitised pkg-name used by
    // the codegen-emitted `run_plan` to reference each Node pkg, so
    // the two strings round-trip 1:1.
    //
    // `proc_macro::tracked_env::var` is still unstable, so we use plain
    // `std::env::var`. Cargo sets `CARGO_PKG_NAME` for every compilation
    // (proc-macro crates inherit the parent crate's env at expansion).
    // The fallback "unknown" only triggers in toolchains that don't set
    // it (none today); it keeps the macro robust against future hosts.
    let pkg_raw = std::env::var("CARGO_PKG_NAME").unwrap_or_else(|_| "unknown".to_string());
    let pkg_sym = sanitize_pkg_name_for_symbol(&pkg_raw);
    let pkg_name_lit = pkg_sym.clone();

    // Phase 216.A.5 — per-Node-pkg `DispatchStrategy` ABI export. The
    // identifier is `__nros_node_<pkg>_dispatch_strategy`, sharing the
    // same sanitised `<pkg>` substring as the diagnostics string above
    // so out-of-tree tools (`nros check`, RTIC dispatch tasks)
    // can resolve the symbol from `CARGO_PKG_NAME` directly.
    let dispatch_fn_name = quote::format_ident!("__nros_node_{}_dispatch_strategy", pkg_sym);
    // Phase 257 (W0-B / D6) — the uniform cross-language install seam.
    let component_install_fn_name = quote::format_ident!("__nros_component_{}_install", pkg_sym);
    // phase-391 W5.3b — per-class slot storage. Emitted HERE, in the macro,
    // because `#node_ty` is concrete at this site: the storage is sized
    // `size_of::<TypedSlot<C>>()` exactly, and a `static` inside the generic
    // install fn would be SHARED across every component class (one static per
    // generic fn, not per monomorphisation — probed, not assumed).
    let component_store_name = quote::format_ident!("__NROS_COMPONENT_{}_SLOT_STORE", pkg_sym);
    let component_present_name = quote::format_ident!("__NROS_NODE_PKG_{}_EXPORT_PRESENT", pkg_sym);
    let component_class_name = quote::format_ident!("__nros_component_{}_class_name", pkg_sym);
    let node_class_leaf = node_ty
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
        .unwrap_or_else(|| "Node".to_string());
    let component_class = format!("{}::{}\0", pkg_sym, node_class_leaf);
    let component_class_len = component_class.len();
    let component_class_bytes =
        LitByteStr::new(component_class.as_bytes(), proc_macro2::Span::call_site());

    // Phase 212.N.7 step-6 — the legacy `#[unsafe(no_mangle)] extern
    // "Rust" fn __nros_component_<pkg>_{register,init,dispatch,tick}`
    // symbols and the `__NROS_COMPONENT_<PKG>_EXPORT_PRESENT` `#[used]`
    // marker are gone. They existed for the Phase 212.M.5.a BSP baker
    // (`freertos-qemu-mps2-an385-bsp` — retired in step-4), which
    // walked the mangled names from a generated `system_main.rs`. The
    // Phase 212.N Entry pkg path calls `<pkg>::register(runtime)`
    // directly through the path API, so the four typed fns now live
    // as local items inside the `register(runtime)` wrapper. The
    // macro emits ONE public item: the wrapper itself.
    let expanded = quote! {
        #root_check

        // Phase 212.N.7 step-3.4 — Entry-pkg-callable `register(runtime)`
        // wrapper. The codegen-emitted `run_plan(runtime)` body
        // (`nros-build::generate_run_plan`) dispatches one
        // `<pkg>::register(runtime)?` call per launch-XML `<node>` entry,
        // so every Node pkg whose `lib.rs` invokes `nros::node!()`
        // gets a stable per-pkg API here.
        //
        // SAFETY (transmutes below): typed `fn(args...) -> ret` /
        // `unsafe fn(args...) -> ret` and the zero-arg
        // `extern "Rust" fn()` aliases share the same ABI representation
        // (one pointer); the transmute is purely a type-level
        // reinterpretation. The impl-side transmute on the other side
        // (`nros::node_runtime`) recovers the same typed signature
        // before invoking — the round-trip is type-preserving so long
        // as both sides agree on the typed signature, which they do
        // (both live in `nros`).
        //
        // Phase 212.M-F.13 path (b): emit references go through
        // `::nros::__macro_support::nros_platform::*` rather than the
        // bare `::nros_platform::*` path so Node pkgs only need
        // a single `nros` dep in their `Cargo.toml`. The
        // `__macro_support` module is a `#[doc(hidden)]` re-export
        // alias maintained by `packages/api/nros/src/lib.rs`.

        // Phase 257 (W0-B / D6) — the uniform cross-language component-install seam.
        // A typed Entry of ANY language calls
        // `__nros_component_<pkg>_install(node, executor, self, params, n_params)` to install this Node
        // onto the shared `Executor` it hands in (`executor` = the entry's
        // `nros::global_handle()` / a node's `executor_handle()` = `*mut Executor`).
        // For a Rust node `_node`/`_self` are unused — it self-creates its node (its
        // `Node::NAME`) on the shared executor (phase-257 D7 Option C). Returns 0 on
        // success, nonzero on a registration error (or -1 without the cffi runtime).
        // `not_unsafe_ptr_arg_deref`: this is a C-ABI export — the raw-ptr
        // params are mandatory (the foreign typed entry hands in the executor
        // handle) and the body is `unsafe`. The deref-safety contract lives on
        // `install_node_typed`'s caller (the entry), not this thin trampoline.
        // phase-391 W5.3b — this class's slot storage: heap-free on the FFI
        // install path, exactly sized because the type is concrete here.
        // Shared by the trampoline below and `register(runtime)`; capacity is
        // the per-class instance cap (NROS_RUNTIME_MAX_CLASS_INSTANCES).
        // phase-391 W5-endgame step 2c (issue 0857) — the store's registry
        // capacities come from the class's own `ENTITY_BOUNDS` (knob caps by
        // default, exact when the class declares them), so a static cell
        // pays for what the class declares, not the worst case.
        #[doc(hidden)]
        static #component_store_name: ::nros::ComponentSlotStorage<
            #node_ty,
            { ::nros::config::MAX_CLASS_INSTANCES },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.publishers },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.service_clients },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.action_clients },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.action_servers },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.service_servers },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.timers },
            { <#node_ty as ::nros::Component>::ENTITY_BOUNDS.extensions },
        > = ::nros::ComponentSlotStorage::new();

        // issue 2568 -- `params` / `n_params` carry the node's launch
        // `<param>` initials as a flat `[name0, value0, ...]` C-string array
        // (null + 0 for none), so `ctx.param(name)` sees them on this road
        // too; before, this seam carried none and a C++ entry's Rust node
        // read every default.
        // issue 2590 -- `name` / `namespace` (each null when the launch states
        // none) and `remaps` / `n_remaps` (a flat `[from0, to0, ...]` array)
        // carry the rest of the node's launch facts, so the node is named and
        // remapped as on the `nros::main!` road.
        // GitHub #7789 -- `qos_overrides` / `n_qos_overrides` (null + 0 for
        // none) carry the node's `qos_overrides.*` table, a `static const`
        // array the entry keeps for the image's lifetime: the node borrows it
        // and folds it into every entity, as on the `nros::main!` road.
        #[allow(clippy::not_unsafe_ptr_arg_deref, clippy::too_many_arguments)]
        #[unsafe(no_mangle)]
        pub extern "C" fn #component_install_fn_name(
            _node: *const ::core::ffi::c_void,
            executor: *mut ::core::ffi::c_void,
            _self: *mut ::core::ffi::c_void,
            params: *const *const ::core::ffi::c_char,
            n_params: usize,
            name: *const ::core::ffi::c_char,
            namespace: *const ::core::ffi::c_char,
            remaps: *const *const ::core::ffi::c_char,
            n_remaps: usize,
            qos_overrides: *const ::nros::__macro::QoSOverrideRow,
            n_qos_overrides: usize,
        ) -> i32 {
            unsafe {
                ::nros::__macro::install_node_typed_with_c_params_in(
                    executor,
                    &#component_store_name,
                    params,
                    n_params,
                    name,
                    namespace,
                    remaps,
                    n_remaps,
                    qos_overrides,
                    n_qos_overrides,
                )
            }
        }

        // issue 2590 -- the install symbol's type, by ONE name. A consumer
        // that anchors the symbol (`NanoRosRuntimeCrate.cmake`) names this
        // alias, so widening the seam cannot leave a second spelling behind;
        // the const below makes the fn and the alias agree at compile time.
        #[doc(hidden)]
        pub type __NrosComponentInstallFn = ::nros::__macro::ComponentInstallFn;
        const _: ::nros::__macro::ComponentInstallFn = #component_install_fn_name;

        #[unsafe(no_mangle)]
        pub static #component_present_name: u8 = 1;

        #[unsafe(no_mangle)]
        pub static #component_class_name: [u8; #component_class_len] = *#component_class_bytes;

        #[unsafe(no_mangle)]
        pub extern "C" fn #dispatch_fn_name() -> u8 {
            <#node_ty as ::nros::Component>::DISPATCH as u8
        }

        /// Owned-spin entry registration. The codegen-emitted
        /// `run_plan(runtime)` body + `nros::main!` owned-spin loop call
        /// `<pkg>::register(runtime)?` once per Node.
        ///
        /// This now installs through the **uniform `install` seam** — the same
        /// `nros::__macro::install_node_typed` path the C / C++ typed entries
        /// use — via a raw `*mut Executor` the runtime sink exposes
        /// (`executor_handle()`), replacing the legacy opaque four-fn-ptr
        /// ~~`register_dispatch_slot_dyn`~~ bridge. The installed component
        /// enrolls in the executor's tick registry, so service-client / action
        /// poll nodes tick.
        ///
        /// References `::nros::__macro::install_node_typed` → `::nros::Executor<'static>`,
        /// gated on `rmw-cffi` inside `nros`; the Node pkg must depend on
        /// `nros` with `rmw-cffi` (every owned-spin example pkg does). A
        /// null handle (a sink with no live executor) maps to
        /// `RuntimeError::NodeRegister`.
        pub fn register(
            runtime: &mut ::nros::__macro_support::nros_platform::RuntimeCtx<'_>,
        ) -> ::core::result::Result<(), ::nros::__macro_support::nros_platform::RuntimeError> {
            let executor = runtime.runtime.executor_handle();
            // SAFETY: `executor` is the runtime sink's live `*mut Executor`
            // (or null, which `install_node_typed_with_launch` rejects as an error).
            // W4a — `runtime.params` carries the launch-baked `<param>` initials.
            // Phase 268 W1 — `runtime.node_identity` carries the launch `<node name= namespace=>`
            // baked by `nros::main!` so `ExecutorSink::create_node` uses the injected identity
            // instead of the `NodeOptions` default (RFC-0046). `None` → backward-compatible.
            // Phase 305 W3 (issue 0255) — `runtime.remaps` carries the launch `<remap>` rules;
            // `ExecutorSink::create_entity` applies them (plus `~`/relative expansion).
            // Issue 0052 — `runtime.qos_overrides` carries the plan's per-topic QoS
            // overrides; `ExecutorSink::create_node` installs them on the node so
            // entity creation folds the matching ones in.
            match unsafe {
                ::nros::__macro::install_node_typed_with_launch_in(
                    executor,
                    &#component_store_name,
                    runtime.params,
                    runtime.node_identity,
                    runtime.remaps,
                    runtime.qos_overrides,
                )
            } {
                0 => ::core::result::Result::Ok(()),
                // Issue 0095 — `-2` is executor callback-table exhaustion; surface
                // the actionable `NROS_EXECUTOR_MAX_CBS` knob, not opaque NodeRegister.
                -2 => ::core::result::Result::Err(
                    ::nros::__macro_support::nros_platform::RuntimeError::ExecutorFull(#pkg_name_lit),
                ),
                _ => ::core::result::Result::Err(
                    ::nros::__macro_support::nros_platform::RuntimeError::NodeRegister(#pkg_name_lit),
                ),
            }
        }
    };

    TokenStream::from(expanded)
}

fn generate_unit_struct_impl(
    name: &syn::Ident,
    impl_generics: &syn::ImplGenerics,
    ty_generics: &syn::TypeGenerics,
    where_clause: Option<&syn::WhereClause>,
    type_name: &str,
    type_hash: &str,
) -> TokenStream {
    let expanded = quote! {
        impl #impl_generics nros_serdes::Serialize for #name #ty_generics #where_clause {
            fn serialize(&self, _writer: &mut nros_serdes::CdrWriter) -> Result<(), nros_serdes::SerError> {
                Ok(())
            }
        }

        impl #impl_generics nros_serdes::Deserialize for #name #ty_generics #where_clause {
            fn deserialize(_reader: &mut nros_serdes::CdrReader) -> Result<Self, nros_serdes::DeserError> {
                Ok(Self {})
            }
        }

        impl #impl_generics nros_core::RosMessage for #name #ty_generics #where_clause {
            const TYPE_NAME: &'static str = #type_name;
            const TYPE_HASH: &'static str = #type_hash;
        }
    };
    TokenStream::from(expanded)
}

/// Derive macro for ROS service types
///
/// # Attributes
///
/// - `#[ros(service_name = "...")]` - Full ROS service name (required)
/// - `#[ros(hash = "...")]` - RIHS service hash (required)
/// - `#[ros(request = "RequestType")]` - Request type name (required)
/// - `#[ros(reply = "ReplyType")]` - Reply type name (required)
///
/// # Example
///
/// ```ignore
/// use nros_macros::RosService;
///
/// #[derive(RosService)]
/// #[ros(service_name = "std_srvs::srv::dds_::Empty_")]
/// #[ros(hash = "abc123...")]
/// #[ros(request = "EmptyRequest")]
/// #[ros(reply = "EmptyReply")]
/// pub struct Empty;
/// ```
#[proc_macro_derive(RosService, attributes(ros))]
pub fn derive_ros_service(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;

    // Extract attributes
    let mut service_name: Option<String> = None;
    let mut service_hash: Option<String> = None;
    let mut request_type: Option<syn::Ident> = None;
    let mut reply_type: Option<syn::Ident> = None;

    for attr in &input.attrs {
        if attr.path().is_ident("ros") {
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("service_name") {
                    let value: LitStr = meta.value()?.parse()?;
                    service_name = Some(value.value());
                } else if meta.path.is_ident("hash") {
                    let value: LitStr = meta.value()?.parse()?;
                    service_hash = Some(value.value());
                } else if meta.path.is_ident("request") {
                    let value: LitStr = meta.value()?.parse()?;
                    request_type = Some(syn::Ident::new(
                        &value.value(),
                        proc_macro2::Span::call_site(),
                    ));
                } else if meta.path.is_ident("reply") {
                    let value: LitStr = meta.value()?.parse()?;
                    reply_type = Some(syn::Ident::new(
                        &value.value(),
                        proc_macro2::Span::call_site(),
                    ));
                }
                Ok(())
            });
        }
    }

    let service_name =
        service_name.unwrap_or_else(|| format!("{}::srv::dds_::{}_", "unknown", name));
    let service_hash = service_hash.unwrap_or_else(|| "0".repeat(64));

    let request_type = match request_type {
        Some(t) => t,
        None => {
            return syn::Error::new_spanned(
                &input,
                "RosService requires #[ros(request = \"...\")]",
            )
            .to_compile_error()
            .into();
        }
    };

    let reply_type = match reply_type {
        Some(t) => t,
        None => {
            return syn::Error::new_spanned(&input, "RosService requires #[ros(reply = \"...\")]")
                .to_compile_error()
                .into();
        }
    };

    let expanded = quote! {
        impl nros_core::RosService for #name {
            type Request = #request_type;
            type Reply = #reply_type;

            const SERVICE_NAME: &'static str = #service_name;
            const SERVICE_HASH: &'static str = #service_hash;
        }
    };

    TokenStream::from(expanded)
}

#[cfg(test)]
mod sanitize_tests {
    use super::sanitize_pkg_name_for_symbol;

    #[test]
    fn plain_pkg_name_is_passthrough() {
        assert_eq!(sanitize_pkg_name_for_symbol("talker_pkg"), "talker_pkg");
    }

    #[test]
    fn hyphens_become_underscores() {
        assert_eq!(sanitize_pkg_name_for_symbol("my-cool-pkg"), "my_cool_pkg");
    }

    #[test]
    fn mixed_specials_become_underscores() {
        assert_eq!(sanitize_pkg_name_for_symbol("a.b+c-d"), "a_b_c_d");
    }

    #[test]
    fn empty_is_empty() {
        assert_eq!(sanitize_pkg_name_for_symbol(""), "");
    }
}
