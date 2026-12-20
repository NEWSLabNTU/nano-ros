//! Per-type descriptor registration — generic seam.
//!
//! (formerly ~~`cyclonedds_register`~~: the seam was already
//! backend-agnostic in behavior; the module/cfg names now match. Cyclone DDS
//! is simply the first descriptor-needing tenant, named only in prose.)
//!
//! Some RMW backends (Cyclone DDS) resolve topic-type descriptors via a
//! runtime registry instead of a static-init table. Each `nros-node`
//! typed creator (`create_publisher`, `create_subscription`,
//! `create_client`, `create_service`, `create_action_*`) routes through
//! `register_type::<M>` *before* asking the cffi vtable to create the
//! entity so the descriptor exists when the backend's `dds_create_topic`
//! (or equivalent) runs.
// issue 0060, Tier 1
//!
//! # No named-backend dependency
//!
//! Previously this module depended directly on `nros-rmw-cyclonedds` and
//! called `nros_rmw_cyclonedds::register::<M>()`, baking a concrete-RMW
//! crate into the platform/RMW-agnostic core executor. It now forwards
//! the message's flattened schema through the generic
//! [`nros_rmw::register_type_descriptor`] seam. The Cyclone backend
//! installs its registrar from its own crate
//! (`nros-rmw-cyclonedds::install_descriptor_registrar`, driven by the
//! `-sys` shim's `nros_rmw_register_backend!` self-registration); zenoh / xrce
//! install nothing, so the seam is a no-op there.
//!
//! # cfg gating (auto-detected, not feature-gated)
//!
//! This module's schema-passing body compiles to a no-op unless
//! `cfg(rmw_needs_type_descriptors)` is on. The cfg is emitted by
//! `nros-node/build.rs` from the `needs-type-descriptors` capability
//! marker feature (no dep edge), which the umbrella
//! `nros/needs-type-descriptors` activates; the backend dep stays the image's.
//! Callers depend on `nros = { features = ["needs-type-descriptors"] }` (the
//! facade adds it for a backend whose descriptor names a
//! `type_register_crate`); the hook lights
//! up automatically — no user-facing feature flag on `nros-node`. Each
//! typed creator calls `register_type::<M>` unconditionally; the body
//! is empty when the cfg is off so zenoh/xrce paths pay nothing. With the
//! cfg on, the caller pays one mutex acquisition + one lookup per creator
//! invocation (idempotent; the backend caches the descriptor on first
//! hit).
//!
//! # Trait bound — `MessageForRmw`
//!
//! A descriptor-needing backend needs [`nros_serdes::schema::Message`]
//! for the static field schema, but `nros-node`'s typed creators
//! historically only constrain `M: nros_core::RosMessage`. Adding
//! `Message` as a super-bound on `RosMessage` breaks every existing
//! codegen-emitted msg crate (they impl `RosMessage` but not yet
//! `Message`). Adding it as a per-method bound on every typed creator
//! touches 30+ sites.
//!
//! Compromise: introduce a helper trait `MessageForRmw` that is **the
//! bound the typed creators use** in place of bare `M: RosMessage`. It is
//! a blanket impl over `RosMessage` whose extra requirement is `Message`
//! when `cfg(rmw_needs_type_descriptors)` is on, and just `RosMessage` when
//! off.
//!
//! Net effect: a msg crate that impls `RosMessage` works as-is for zenoh
//! + xrce builds; for cyclonedds builds it must additionally impl
//! `Message`. The codegen template (`nros-cli` — separate repo) emits
//! both impls for every generated msg crate.
//!
//! # Error mapping
//!
//! A registrar failure flattens onto [`crate::NodeError::Transport`] with
//! [`nros_rmw::TransportError::PublisherCreationFailed`]. The choice not
//! to add a dedicated `NodeError` variant is deliberate: the C/C++ FFI
//! shim widens to a single `rcl_ret_t`, and the failure mode
//! (out-of-capacity registry, descriptor build error, etc.) is a "topic
//! could not be created" from the caller's perspective.

use nros_core::RosMessage;

/// Bound used in place of bare `RosMessage` on typed creators.
///
/// Equivalent to `RosMessage` without `cfg(rmw_needs_type_descriptors)`;
/// equal to `RosMessage + nros_serdes::schema::Message` with it.
///
/// See module-level docs for the rationale.
#[cfg(rmw_needs_type_descriptors)]
pub trait MessageForRmw: RosMessage + nros_serdes::schema::Message {}

#[cfg(rmw_needs_type_descriptors)]
impl<T> MessageForRmw for T where T: RosMessage + nros_serdes::schema::Message {}

// phase-380 W4 — this arm deliberately does NOT require `schema::Message`.
//
// I tightened it to match the descriptor arm so the subscription size assertion
// could be universal, and it broke a documented user-facing pattern: a
// hand-written message type that implements `RosMessage` + `Serialize` +
// `Deserialize` and no schema. `examples/linux/rust/custom-msg` exists to
// demonstrate exactly that, and its `SensorReading` stopped compiling. Requiring
// a schema here would make codegen mandatory for anyone subscribing to their own
// type, which is a much larger decision than a build assertion is worth.
#[cfg(not(rmw_needs_type_descriptors))]
pub trait MessageForRmw: RosMessage {}

#[cfg(not(rmw_needs_type_descriptors))]
impl<T> MessageForRmw for T where T: RosMessage {}

// ============================================================================
// register_type::<M>() — the K.7.6.b hook
// ============================================================================

/// Register `M`'s topic-type descriptor with whichever RMW backend
/// installed the generic descriptor seam (`nros_rmw::register_type_descriptor`).
///
/// No-op when `cfg(rmw_needs_type_descriptors)` is off (zenoh / xrce builds
/// never compile the schema-passing body). With the cfg on, flattens
/// `M`'s static schema (`TYPE_NAME` + `FIELDS`) and forwards it to the
/// installed [`nros_rmw::TypeDescriptorRegistrar`] — Cyclone DDS installs
/// one from its own crate (`nros-rmw-cyclonedds::install_descriptor_registrar`),
/// so the core executor no longer needs a named dependency on the Cyclone
/// shim. The first call for a given type builds + caches the descriptor;
/// subsequent calls are O(1) lookups inside the backend.
///
/// Returns `Ok(())` on success (including the "no descriptor-needing
/// backend installed" no-op), or
/// `NodeError::Transport(TransportError::PublisherCreationFailed)` on a
/// backend-side build/registry failure.
#[allow(unused_variables)] // M unused without the cfg
#[inline]
pub fn register_type<M: MessageForRmw>() -> Result<(), crate::NodeError> {
    #[cfg(rmw_needs_type_descriptors)]
    {
        // SAFETY-OF-INPUT: `M: Message` is enforced by the `MessageForRmw`
        // bound under `rmw_needs_type_descriptors`, so `TYPE_NAME` / `FIELDS`
        // are available and the registrar receives the schema it expects.
        nros_rmw::register_type_descriptor(
            <M as nros_serdes::schema::Message>::TYPE_NAME,
            <M as nros_serdes::schema::Message>::FIELDS,
        )
        .map_err(|err| {
            #[cfg(feature = "log")]
            log::error!(
                "nros_rmw::register_type_descriptor::<{}>() failed: {:?}",
                <M as nros_serdes::schema::Message>::TYPE_NAME,
                err
            );
            let _ = err; // silence unused without log
            crate::NodeError::Transport(err)
        })?;
    }
    Ok(())
}

/// The receive-buffer hint to hand the backend for `M`.
///
/// The hint describes THE MESSAGE, not the buffer the executor happens to have.
/// Until now the registration passed `RX_BUF` — the arena slot size — so a
/// 64-byte type and a 4 KiB type produced the same hint, and the backend's size
/// class was chosen from a number that says nothing about either.
///
/// Returns the type's own bound when there is one; otherwise the size the
/// caller STATED (`.rx_buffer::<N>()`, the `_sized` forms), and otherwise
/// nothing, so the backend uses its image default. A buffer the caller did not
/// name is not a claim about the samples: handing it over is how a polling
/// subscription of an unbounded type was refused past zenoh's largest class,
/// and C, C++ and Rust polling already state nothing there. One rule for every
/// road.
///
/// One arm on every backend: the bound is read from
/// `RosMessage::MAX_SERIALIZED_BOUND`, which codegen emits for every generated
/// type. Until then it came from `nros_serdes::schema::Message`, which
/// `MessageForRmw` carries only on Cyclone, so zenoh and XRCE (the backends with
/// the small/large size classes this hint routes) always got `default`.
///
/// This does NOT by itself let a large type through — `create_subscription`
/// still gates on the arena knob, and sizing the arena per type needs a
/// const-generic argument only codegen can supply. What it does
/// is make the number the backend routes on describe the message.
// GitHub #6984 (the polling refusal), #6991 (one rule for every road).
pub const fn subscription_rx_hint<M: MessageForRmw>(stated: Option<usize>) -> Option<usize> {
    match <M as RosMessage>::MAX_SERIALIZED_BOUND {
        Some(bound) => Some(bound),
        None => stated,
    }
}

/// The number of BYTES a buffered subscription's arena slot
/// needs for `M`, given the caller's own ceiling `rx_buf`, or `None` when `M`
/// has NO BOUND.
///
/// Distinct from [`subscription_rx_hint`] on purpose, and the difference is the
/// whole point: the hint describes the MESSAGE and is handed to the backend, so
/// it is the bound alone. This describes OUR STORAGE, so it is clamped by what
/// the caller asked for. A type whose bound EXCEEDS `rx_buf` keeps `rx_buf` --
/// growing it here would silently spend arena the caller budgeted elsewhere and
/// can exhaust it (`report_arena_exhausted`), and the too-small case is already
/// diagnosed by `report_dropped_take` and refused at build time on the
/// declarative path by `subscription_buffer_ok`.
///
/// `max_serialized_bound` takes the LARGER of XCDR1 and XCDR2, which is the
/// rule a RECEIVE buffer needs: this stack WRITES XCDR1, but a peer chooses the
/// encoding, and XCDR2 adds a 4-byte DHEADER and aligns differently. The C
/// constants say the same thing (`{PREFIX}_RX_MAX_SERIALIZED_SIZE` in
/// `packs/c/message.h.jinja`); sizing from XCDR1 alone is a trap.
///
/// # Why `Option` and not a fallback
///
/// Every message type is REQUIRED to carry a bound -- stated in the `.msg`
/// (`string<=64`) or as a `cap` in `nros-codegen.toml` -- so a type without one
/// is an error to be reported, not a case to be absorbed. Returning `rx_buf`
/// here would be exactly the substitution the sizing rules forbid: `None` from
/// `max_serialized_bound` means "no bound EXISTS", never "unknown", and a buffer
/// sized from a fallback is the failure that rule was written to prevent.
/// Propagating the `None` makes the fallback impossible to write by accident and
/// leaves the caller to raise a diagnostic naming the type -- the same shape the
/// C header takes, where naming an unbounded type's size constant is a
/// deliberate compile error (`unbounded_token` / `unbounded_reason`).
///
/// Unlike its two neighbours this takes `nros_serdes::schema::Message` DIRECTLY
/// rather than `MessageForRmw`, so it needs no `rmw_needs_type_descriptors`
/// split: the caller that opts in supplies the schema bound itself. That is
/// deliberate -- the bound is a property of the TYPE, not of the backend, and
/// the non-descriptor arm of `MessageForRmw` deliberately does not require a
/// schema (a hand-written message type must keep working). Under
/// that arm the two neighbours can only answer "no opinion"; this one is simply
/// not reachable without a schema, which is the honest shape.
pub const fn subscription_rx_bytes<M: nros_serdes::schema::Message>(
    rx_buf: usize,
) -> Option<usize> {
    rx_bytes_for_bound(nros_serdes::size::max_serialized_bound::<M>(), rx_buf)
}

/// The arena-slot rule of [`subscription_rx_bytes`], over a bound already in
/// hand. One body, so the opt-in spelling (which names the schema) and the
/// default one (which reads `RosMessage::MAX_SERIALIZED_BOUND`, issue 1179)
/// cannot frame or clamp differently.
const fn rx_bytes_for_bound(bound: Option<usize>, rx_buf: usize) -> Option<usize> {
    match bound {
        Some(bound) => {
            let framed = transport_framed(bound);
            Some(if framed < rx_buf { framed } else { rx_buf })
        }
        None => None,
    }
}

/// Round a serialized size up to the 4-byte multiple a receive buffer must be
/// able to hold.
///
/// The message is `bound` bytes. What a transport DELIVERS can be up to three
/// bytes more, and a buffer sized to `bound` exactly refuses those bytes rather
/// than truncating them — correctly, and with the message lost.
///
/// Measured, not assumed. A 25-byte `std_msgs/String` published by ROS 2 Humble
/// over stock `rmw_cyclonedds` arrives at the Cyclone backend as
/// `len:28 hdr:00010000 cdr:25` — three bytes of RTPS submessage alignment added
/// by the SENDER, with the encapsulation options reading `0000` rather than
/// `0003`, so the pad is not discoverable from the header either. The backend
/// hands back exactly what the wire gave it (issues 0969 / 0970), which is why
/// the pad reaches buffer sizing now instead of being absorbed by a re-encode.
///
/// Deliberately NOT folded into `max_serialized_bound`. That answers "how big is
/// this message", and issue 0964 exists because that number had been fudged
/// before — it stays exact. Framing is the transport's, so it is applied where a
/// RECEIVE BUFFER is sized and nowhere else.
///
/// Four is not a Cyclone number: RTPS aligns submessages to 4, so it is the
/// alignment any DDS peer can impose. A transport that framed more coarsely
/// would need its own allowance, which is why this is a named function and not
/// a `+ 3`.
///
/// `rosidl_codegen::bounds::transport_framed` is the same rule for the C and C++
/// constants; the two cite each other so they cannot drift apart.
const fn transport_framed(bound: usize) -> usize {
    bound.next_multiple_of(4)
}

/// Can a default-sized receive buffer hold every message of `M`?
///
/// `true` when it can, and when `M` states no bound: an unbounded type, or a
/// hand-written one that does not override `RosMessage::MAX_SERIALIZED_BOUND`
/// (nothing to prove, so the honest answer for a build assertion is "no
/// objection").
///
/// One arm on every backend. It used to answer `true`
/// unconditionally wherever `MessageForRmw` carries no schema (zenoh, XRCE),
/// because the bound was unreachable there. The bound now rides on
/// `RosMessage`, so the assertion that a sample cannot be received-and-dropped
/// holds on every backend, not only on Cyclone.
pub const fn subscription_buffer_ok<M: MessageForRmw>() -> bool {
    // `bound_fits`'s predicate over the bound `RosMessage` carries: an
    // unbounded type has nothing to prove (issue 1179 -- one arm now).
    match <M as RosMessage>::MAX_SERIALIZED_BOUND {
        Some(bound) => crate::config::DEFAULT_RX_BUF_SIZE >= bound,
        None => true,
    }
}

/// The receive-buffer size a subscription to `M` gets WITHOUT
/// asking, or `None` when there is nothing to derive from.
///
/// This is the inversion the wave is: before it, a subscription that named no
/// number was charged `DEFAULT_RX_BUF_SIZE` per slot and the type's own bound
/// reached the arena only if the consumer wrote
/// `TypedSubscriptionBuilder::rx_buffer_from_type`
/// or `nros::rx_buffer_for!`. A consumer who did not know those exist got the
/// global, silently — the same failure the derivation was written to prevent.
/// Now the derivation is the default and `.rx_buffer::<N>()` is the opt-out.
///
/// # `None` is never a fallback, it is "no answer exists"
///
/// Two DIFFERENT facts both produce `None`, and neither may be turned into a
/// number here:
///
/// * **`M` has no bound.** An unbounded member means no bound EXISTS, and
///   inventing one is the substitution that rule forbids. The opt-in spelling
///   refuses to compile in this case ([`subscription_rx_bytes`] returns `None`
///   and `rx_buffer_from_type`'s `const` assert reads it); the DEFAULT path
///   cannot refuse, because that would make a bound mandatory for every message
///   type in every image at once, so it keeps the caller's `RX_BUF` — which is
///   exactly what it was charged before this wave, so no image moves.
/// * **`M` states no bound.** A hand-written message type that does not
///   override `RosMessage::MAX_SERIALIZED_BOUND` keeps the `None` default and
///   so keeps the caller's `RX_BUF`, as above. Every generated type states it,
///   so on zenoh and XRCE too a subscription that names no
///   number is sized from its type. Until then this arm was `None` for every
///   type on any backend without `type-descriptors`, because `MessageForRmw`
///   carries a schema only on Cyclone (kept that way so a
///   hand-written type keeps working).
pub const fn default_subscription_rx_bytes<M: MessageForRmw>(rx_buf: usize) -> Option<usize> {
    rx_bytes_for_bound(<M as RosMessage>::MAX_SERIALIZED_BOUND, rx_buf)
}

/// The arena slot a TYPED subscription of `M` gets: the size the
/// caller NAMED (`.rx_buffer::<N>()`) verbatim, else the type's own bound
/// ([`default_subscription_rx_bytes`]), else `rx_buf` where `M` states none.
///
/// One rule for every typed registration (the buffered path, `.message_info()`
/// and `.safety()`), so their slots cannot be sized by two spellings of it.
pub const fn subscription_slot_bytes<M: MessageForRmw>(
    named: Option<usize>,
    rx_buf: usize,
) -> usize {
    match named {
        Some(n) => n,
        None => match default_subscription_rx_bytes::<M>(rx_buf) {
            Some(n) => n,
            None => rx_buf,
        },
    }
}

/// The arena slot a TYPE-ERASED Rust subscription gets: the
/// larger of `rx_buf` and the bound its caller stated (`backend_hint`).
///
/// The hint used to reach the backend alone, so the backend's ring held a
/// large sample and the executor's `rx_buf` slot (1024 B by default) could
/// not: the take refused it and the callback never ran. The C registrations
/// already size their slot from the hint; this is the Rust type-erased half.
/// Never smaller than `rx_buf`, so an image whose caller states a small hint
/// keeps the slot it had. The arena model prices each subscription at its
/// type's bound already, and a slot that does not fit the arena is refused at
/// registration (`arena_alloc_with_trailing`), never at take.
// GitHub #7309.
pub const fn type_erased_slot_bytes(backend_hint: Option<usize>, rx_buf: usize) -> usize {
    match backend_hint {
        Some(h) if h > rx_buf => h,
        _ => rx_buf,
    }
}

/// Issue 3065: this crate's lib test binary runs its tests as threads, so the
/// `nros_rmw::sync::Mutex` it reaches must be a real lock (`sync-spin`, from
/// this crate's dev-dependencies), not the single-thread `RefCell` fallback.
/// The fallback panics `already borrowed` when a second thread enters while
/// the first holds it, which is exactly the step below; a real lock waits.
#[cfg(test)]
mod rmw_mutex_is_a_lock_in_tests {
    extern crate std;

    #[test]
    fn a_second_thread_waits_for_the_rmw_mutex_instead_of_panicking() {
        use std::sync::{Arc, Barrier};
        static M: nros_rmw::sync::Mutex<u32> = nros_rmw::sync::Mutex::new(0);
        let inside = Arc::new(Barrier::new(2));
        let holder = {
            let inside = inside.clone();
            std::thread::spawn(move || {
                M.with(|v| {
                    inside.wait();
                    std::thread::sleep(core::time::Duration::from_millis(20));
                    *v += 1;
                });
            })
        };
        // The holder is inside `with` now, and stays there for 20 ms.
        inside.wait();
        M.with(|v| *v += 1);
        holder.join().expect("the holding thread");
        assert_eq!(M.with(|v| *v), 2, "nros-node: both increments landed");
    }
}
