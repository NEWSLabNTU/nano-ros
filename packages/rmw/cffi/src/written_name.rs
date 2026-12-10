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
//! So that case fails CLOSED. On one thread, nesting only ever re-stages the
//! pair already held (a binding's scope around the executor, whose session
//! stages the same names), or stages nothing. An attempt to stage a
//! DIFFERENT pair while the slot is held can therefore only be a concurrent
//! registration, and it marks the slot contended for the rest of the
//! process: [`contended`] answers true, and the adapter refuses every
//! endpoint it creates from then on, so the census fails loudly instead of
//! recording a spelling that may belong to another endpoint. A probe declares
//! from one thread (`nros::metadata_mode`), so it never meets this; the flag
//! is what makes that invariant checked rather than assumed. A per-thread
//! slot would avoid the question, but the probe images are `no_std` and have
//! no thread-local storage to put it in.

#[cfg(feature = "recorder-slot")]
mod slot {
    use nros_rmw::sync::Mutex;

    /// Longest name the slot holds; a longer one is not staged. Matches the
    /// session's own name buffer, so nothing a session accepts is refused here.
    pub(super) const LEN: usize = 256;

    pub(super) struct Slot {
        pub occupied: bool,
        /// Set, never cleared, when a different pair was offered while the
        /// slot was held; see the module doc.
        pub contended: bool,
        pub written: [u8; LEN],
        pub written_len: usize,
        pub resolved: [u8; LEN],
        pub resolved_len: usize,
    }

    static SLOT: Mutex<Slot> = Mutex::new(Slot {
        occupied: false,
        contended: false,
        written: [0; LEN],
        written_len: 0,
        resolved: [0; LEN],
        resolved_len: 0,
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
            let owns = slot::with(|s| {
                if s.occupied {
                    // The same pair is a same-thread nesting; anything else
                    // can only be another thread (module doc).
                    if s.written[..s.written_len] != *w || s.resolved[..s.resolved_len] != *r {
                        s.contended = true;
                    }
                    return false;
                }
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

/// Whether two registrations ever staged different names at once in this
/// process. Once true it stays true, and the adapter refuses every endpoint it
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
        let len = slot::with(|s| {
            if !s.occupied {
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
