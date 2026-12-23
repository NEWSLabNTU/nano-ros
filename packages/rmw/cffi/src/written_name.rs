//! The name an endpoint was WRITTEN as, carried past the C vtable.
//!
//! `TopicInfo::source_name` / `ServiceInfo::source_name` state the spelling the
//! code used (`chatter`, `~/x`) beside the resolved wire name. The C ABI has no
//! field for it, and it should not grow one: no transport needs it, and the one
//! reader is the recording backend (`nros-rmw-metadata`), which is a RUST
//! backend registered through [`crate::RustBackendAdapter`] in the same image.
//! So the spelling crosses the vtable here, in-process, and the adapter puts it
//! back on the `TopicInfo` / `ServiceInfo` its backend receives.
//!
//! Two producers stage a spelling:
//!
//! - [`crate::CffiSession`]'s `create_*`, for the duration of the vtable call,
//!   when the caller set `source_name` on the info it handed over;
//! - a language binding (`nros-c`, `nros-cpp`) around a REGISTRATION call,
//!   where the executor builds the info itself from the resolved name and has
//!   no written one: [`WrittenNameScope::enter`]. An action registration
//!   creates five endpoints under `<action>/_action/<x>`, so a staged action
//!   name also answers for those, with the same suffix on the written name.
//!
//! A subscription the runtime moved onto its E2E companion topic crosses the
//! vtable under the companion topic and the companion message type, so the
//! topic and type the code declared (`TopicInfo::companion_of`) would be lost
//! on the way to the recorder. [`crate::CffiSession`]'s `create_subscription`
//! stages that pair for the duration of the vtable call
//! ([`CompanionOfScope::enter`]), keyed by the companion topic, and the
//! adapter puts it back ([`companion_of`]). A binding's written-name stage is
//! usually already held around that call; the two use separate slots, so a
//! held written-name stage never blocks the companion stage.
//!
//! Only an image that links the recorder (`recorder-slot`) keeps the slot.
//! Everywhere else staging is a no-op and the adapter reports `None`, so a
//! transport build pays nothing and can never be handed a spelling.
//!
//! A lookup answers only for the exact resolved name that was staged. One slot
//! serves the process, and a lookup cannot tell which thread staged it: a
//! second thread registering an endpoint with the SAME resolved name while
//! the slot is held would read the first thread's spelling. That is the
//! dangerous direction, because the contract join attributes a row by its
//! written name, so a borrowed spelling can attach a depth to the wrong
//! endpoint and under-size it.
//!
//! So that case fails CLOSED. A stage records the thread that made it (the C
//! library's `pthread_self`: the recorder only runs in a host probe, which
//! always links one). Any [`WrittenNameScope::enter`] or [`lookup`] from
//! ANOTHER thread while the slot is held marks the slot contended for the
//! rest of the process, whether or not that caller staged anything:
//! [`contended`] answers true, a lookup answers nothing, and the adapter
//! refuses every endpoint it creates from then on, so the census fails
//! loudly instead of recording a spelling that may belong to another
//! endpoint. On the owning thread, a nested `enter` (a binding's scope around
//! the executor, whose session stages again; an action's endpoints under the
//! action's name) is simply refused and the outer stage answers. A probe
//! declares from one thread (`nros::metadata_mode`), so it never meets the
//! contended case; the flag is what makes that invariant checked rather than
//! assumed. A per-thread slot would avoid the question, but the probe images
//! are `no_std` and have no thread-local storage to put it in. Off Linux and
//! macOS the owner is not known, and the slot relies on the invariant alone.

#[cfg(feature = "recorder-slot")]
mod slot {
    use nros_rmw::sync::Mutex;

    /// Longest name the slot holds; a longer one is not staged. Matches the
    /// session's own name buffer, so nothing a session accepts is refused here.
    pub(super) const LEN: usize = 256;

    pub(super) struct Slot {
        pub occupied: bool,
        /// The thread that staged the held pair (see [`super::current_thread`]).
        pub owner: usize,
        /// Set, never cleared, when a different pair was offered while the
        /// slot was held; see the module doc.
        pub contended: bool,
        pub written: [u8; LEN],
        pub written_len: usize,
        pub resolved: [u8; LEN],
        pub resolved_len: usize,
        /// The companion pair's own stage (`super::CompanionOfScope`):
        /// held, by which thread, under which wire name, and the declared
        /// topic and type.
        pub companion_occupied: bool,
        pub companion_owner: usize,
        pub companion_wire: [u8; LEN],
        pub companion_wire_len: usize,
        pub companion_name: [u8; LEN],
        pub companion_name_len: usize,
        pub companion_type: [u8; LEN],
        pub companion_type_len: usize,
    }

    static SLOT: Mutex<Slot> = Mutex::new(Slot {
        occupied: false,
        owner: 0,
        contended: false,
        written: [0; LEN],
        written_len: 0,
        resolved: [0; LEN],
        resolved_len: 0,
        companion_occupied: false,
        companion_owner: 0,
        companion_wire: [0; LEN],
        companion_wire_len: 0,
        companion_name: [0; LEN],
        companion_name_len: 0,
        companion_type: [0; LEN],
        companion_type_len: 0,
    });

    /// Run `f` on the slot under its lock. `f` copies bytes and returns; it
    /// never calls out, so the lock is held for a few hundred bytes of copy.
    pub(super) fn with<R>(f: impl FnOnce(&mut Slot) -> R) -> R {
        SLOT.with(f)
    }
}

/// Largest written name [`lookup`] can hand back, action suffix included.
/// Zero without the recorder, so the buffer a caller sizes from it costs a
/// transport build no stack.
pub const LOOKUP_LEN: usize = if cfg!(feature = "recorder-slot") {
    320
} else {
    0
};

/// The suffix every action endpoint name carries after the action's own name.
#[cfg(feature = "recorder-slot")]
const ACTION_INFIX: &str = "/_action/";

/// A staged written name, cleared when dropped.
///
/// Hold it across the call that creates the endpoint. It owns no borrow: the
/// names are copied, so it can live beside the resolved name it was built
/// from.
#[must_use = "the written name is staged only while the scope is alive"]
pub struct WrittenNameScope {
    #[cfg(feature = "recorder-slot")]
    owns: bool,
}

impl WrittenNameScope {
    /// Stage `written` as the spelling of the endpoint whose resolved name is
    /// `resolved`. A no-op in an image without the recorder, when the slot is
    /// held by another scope, or when either name is longer than the slot.
    pub fn enter(written: &str, resolved: &str) -> Self {
        #[cfg(feature = "recorder-slot")]
        {
            let (w, r) = (written.as_bytes(), resolved.as_bytes());
            if w.len() > slot::LEN || r.len() > slot::LEN {
                return Self { owns: false };
            }
            let me = current_thread();
            let owns = slot::with(|s| {
                if s.occupied {
                    // A nested stage on the owning thread is refused and the
                    // outer one answers; from any other thread it is
                    // contention (module doc).
                    if s.owner != me {
                        s.contended = true;
                    }
                    return false;
                }
                s.owner = me;
                s.written[..w.len()].copy_from_slice(w);
                s.written_len = w.len();
                s.resolved[..r.len()].copy_from_slice(r);
                s.resolved_len = r.len();
                s.occupied = true;
                true
            });
            Self { owns }
        }
        #[cfg(not(feature = "recorder-slot"))]
        {
            let _ = (written, resolved);
            Self {}
        }
    }

    /// Stage `written` if there is one; see [`Self::enter`].
    pub fn enter_if(written: Option<&str>, resolved: &str) -> Self {
        match written {
            Some(w) => Self::enter(w, resolved),
            None => Self::none(),
        }
    }

    /// A scope that stages nothing.
    pub const fn none() -> Self {
        Self {
            #[cfg(feature = "recorder-slot")]
            owns: false,
        }
    }
}

impl Drop for WrittenNameScope {
    fn drop(&mut self) {
        #[cfg(feature = "recorder-slot")]
        if self.owns {
            slot::with(|s| {
                s.occupied = false;
                s.written_len = 0;
                s.resolved_len = 0;
            });
        }
    }
}

/// The calling thread, as the C library names it. Only compared for equality.
///
/// Declared as `usize` only where `pthread_t` IS an integer or a pointer
/// (Linux: `unsigned long`; macOS: a pointer), so `==` is a faithful
/// `pthread_equal`. POSIX leaves `pthread_t` opaque elsewhere, and those
/// targets take the invariant-only arm below.
///
/// A thread id can be reused after its thread exits, but not while it holds
/// the slot: the slot is held only while the owner's scope is alive on that
/// thread's stack, so an owner cannot exit mid-hold.
#[cfg(all(
    feature = "recorder-slot",
    any(target_os = "linux", target_os = "macos")
))]
fn current_thread() -> usize {
    unsafe extern "C" {
        fn pthread_self() -> usize;
    }
    // SAFETY: `pthread_self` takes no arguments, cannot fail, and returns an
    // opaque handle that is only compared, never dereferenced.
    unsafe { pthread_self() }
}

/// Where `pthread_t` is not known to be an integer or a pointer, the owner is
/// unknown; every caller looks like the owner and the single-threaded-probe
/// invariant stands alone (module doc).
#[cfg(all(
    feature = "recorder-slot",
    not(any(target_os = "linux", target_os = "macos"))
))]
fn current_thread() -> usize {
    0
}

/// Whether two threads ever met at the slot in this process. Once true it stays true, and the adapter refuses every endpoint it
/// creates; see the module doc. Always false without the recorder.
pub fn contended() -> bool {
    #[cfg(feature = "recorder-slot")]
    {
        slot::with(|s| s.contended)
    }
    #[cfg(not(feature = "recorder-slot"))]
    {
        false
    }
}

/// The written spelling of the endpoint the backend is about to create under
/// `resolved`, copied into `out`, if one is staged for it.
///
/// Answers for the staged resolved name itself, and for an action endpoint
/// under it (`/<action>/_action/<x>`, the form `ActionInfo` builds), which gets
/// `<written>/_action/<x>`.
///
/// Also read by the recorder's registration observer, which hears the
/// resolved name of a subscription it filed under the written one.
#[cfg_attr(not(feature = "recorder-slot"), allow(unused_variables))]
pub fn lookup<'b>(resolved: &str, out: &'b mut [u8; LOOKUP_LEN]) -> Option<&'b str> {
    #[cfg(feature = "recorder-slot")]
    {
        let me = current_thread();
        let len = slot::with(|s| {
            if !s.occupied {
                return None;
            }
            // A read from a thread that does not own the stage may be asking
            // about a different endpoint with the same resolved name.
            if s.owner != me {
                s.contended = true;
                return None;
            }
            let staged = core::str::from_utf8(&s.resolved[..s.resolved_len]).ok()?;
            let written = core::str::from_utf8(&s.written[..s.written_len]).ok()?;
            if resolved == staged {
                out[..written.len()].copy_from_slice(written.as_bytes());
                return Some(written.len());
            }
            // `ActionInfo::sub_name` writes `/<action trimmed of '/'>/_action/<x>`.
            let base = staged.trim_matches('/');
            let suffix = resolved
                .strip_prefix('/')?
                .strip_prefix(base)?
                .strip_prefix(ACTION_INFIX)?;
            let head = written.trim_end_matches('/');
            let total = head.len() + ACTION_INFIX.len() + suffix.len();
            if total > LOOKUP_LEN {
                return None;
            }
            let mut at = 0;
            for part in [head, ACTION_INFIX, suffix] {
                out[at..at + part.len()].copy_from_slice(part.as_bytes());
                at += part.len();
            }
            Some(total)
        })?;
        core::str::from_utf8(&out[..len]).ok()
    }
    #[cfg(not(feature = "recorder-slot"))]
    {
        None
    }
}

/// A staged companion pair, cleared when dropped: the topic and type the code
/// declared for a subscription the runtime moved onto its companion topic.
///
/// Hold it across the call that creates the subscription. Like
/// [`WrittenNameScope`] it owns no borrow, and it is a no-op without the
/// recorder.
#[must_use = "the companion pair is staged only while the scope is alive"]
pub struct CompanionOfScope {
    #[cfg(feature = "recorder-slot")]
    owns: bool,
}

impl CompanionOfScope {
    /// Stage `original`, the declared `(topic, type)`, for the subscription
    /// about to be created under the companion topic `wire`. Stages nothing
    /// when `original` is `None`, when the slot is held, or when a name is
    /// longer than the slot. Another thread meeting the held slot marks it
    /// [`contended`], as a written-name stage does.
    pub fn enter(wire: &str, original: Option<(&str, &str)>) -> Self {
        #[cfg(feature = "recorder-slot")]
        {
            let Some((name, type_name)) = original else {
                return Self { owns: false };
            };
            let (w, n, t) = (wire.as_bytes(), name.as_bytes(), type_name.as_bytes());
            if w.len() > slot::LEN || n.len() > slot::LEN || t.len() > slot::LEN {
                return Self { owns: false };
            }
            let me = current_thread();
            let owns = slot::with(|s| {
                if s.companion_occupied {
                    if s.companion_owner != me {
                        s.contended = true;
                    }
                    return false;
                }
                s.companion_owner = me;
                s.companion_wire[..w.len()].copy_from_slice(w);
                s.companion_wire_len = w.len();
                s.companion_name[..n.len()].copy_from_slice(n);
                s.companion_name_len = n.len();
                s.companion_type[..t.len()].copy_from_slice(t);
                s.companion_type_len = t.len();
                s.companion_occupied = true;
                true
            });
            Self { owns }
        }
        #[cfg(not(feature = "recorder-slot"))]
        {
            let _ = (wire, original);
            Self {}
        }
    }
}

impl Drop for CompanionOfScope {
    fn drop(&mut self) {
        #[cfg(feature = "recorder-slot")]
        if self.owns {
            slot::with(|s| {
                s.companion_occupied = false;
                s.companion_wire_len = 0;
                s.companion_name_len = 0;
                s.companion_type_len = 0;
            });
        }
    }
}

/// The declared `(topic, type)` of the subscription the backend is about to
/// create under the companion topic `wire`, copied into `name_out` and
/// `type_out`, if one is staged for it ([`CompanionOfScope`]).
#[cfg_attr(not(feature = "recorder-slot"), allow(unused_variables))]
pub fn companion_of<'b>(
    wire: &str,
    name_out: &'b mut [u8; LOOKUP_LEN],
    type_out: &'b mut [u8; LOOKUP_LEN],
) -> Option<(&'b str, &'b str)> {
    #[cfg(feature = "recorder-slot")]
    {
        let me = current_thread();
        let (name_len, type_len) = slot::with(|s| {
            if !s.companion_occupied {
                return None;
            }
            // A read from another thread may be about another subscription
            // with the same companion topic.
            if s.companion_owner != me {
                s.contended = true;
                return None;
            }
            if &s.companion_wire[..s.companion_wire_len] != wire.as_bytes() {
                return None;
            }
            let (n, t) = (s.companion_name_len, s.companion_type_len);
            name_out[..n].copy_from_slice(&s.companion_name[..n]);
            type_out[..t].copy_from_slice(&s.companion_type[..t]);
            Some((n, t))
        })?;
        let name = core::str::from_utf8(&name_out[..name_len]).ok()?;
        let type_name = core::str::from_utf8(&type_out[..type_len]).ok()?;
        Some((name, type_name))
    }
    #[cfg(not(feature = "recorder-slot"))]
    {
        None
    }
}
