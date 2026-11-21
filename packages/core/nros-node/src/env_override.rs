//! What the process environment overrode, applied where the statement lives.
//!
//! `NROS_NODE_NAME`, `NROS_NODE_NAMESPACE` and `NROS_SESSION_MODE` are
//! RESPECT rows: on a process with an environment, a set
//! variable wins over what the image states. Two of those statements do not
//! live in the boot config this crate resolves:
//!
//! * a node's NAME and NAMESPACE are given where the node is created (the
//!   launch file's `<node name= namespace=>`, or the application's own
//!   `create_node("talker")`), not on the session. Resolving the variables
//!   into `ExecutorConfig` only renamed the session and the default node, so a
//!   component or application-named node kept its own name while the read made
//!   the variable look supported;
//! * the session MODE is stated in the middleware file (`rmw/zenoh.json5`'s
//!   `mode`), which the build bakes into the session properties
//!   ([`crate::executor::session_props`]).
//!
//! So the hosted edge (`nros::env`, the one reader) records what the
//! environment said here, and this crate applies it at those two places:
//! [`crate::executor::node_record::NodeBuilder::build`] names every node with
//! [`node_name`](crate::env_override::node_name) /
//! [`namespace`](crate::env_override::namespace), and the session open drops
//! the baked `mode` property when the environment chose the mode
//! ([`crate::executor::session_props::with_session_properties`]).
//!
//! The rename is stock rcl's global `__node:=` / `__ns:=` remap: it applies to
//! every node the process creates. Tables keyed by a node's DECLARED identity
//! (launch remap rules, argv `node:` rules, node lookup by name) compare both
//! sides through [`node_name`](crate::env_override::node_name) /
//! [`namespace`](crate::env_override::namespace), which are idempotent, so a
//! rule written for the launch's `talker` still finds the node the
//! environment renamed.
//!
//! Nothing sets these on a target with no environment, so there every function
//! here answers "not overridden" and a node keeps the name it was given.

// RFC-0140 D9 (the rows), D11 (the one reader sets these); issue 2739.

use nros_rmw::SessionMode;
use portable_atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering};

/// One overridden string: a `'static` slice stored as pointer and length.
struct Slot {
    ptr: AtomicPtr<u8>,
    len: AtomicUsize,
}

impl Slot {
    const fn new() -> Self {
        Self {
            ptr: AtomicPtr::new(core::ptr::null_mut()),
            len: AtomicUsize::new(0),
        }
    }

    fn set(&self, value: Option<&'static str>) {
        // Boot-only, one writer, and every writer stores the same environment:
        // hide the old value, publish the length, then the pointer.
        self.ptr.store(core::ptr::null_mut(), Ordering::Release);
        match value {
            Some(s) => {
                self.len.store(s.len(), Ordering::Release);
                self.ptr.store(s.as_ptr() as *mut u8, Ordering::Release);
            }
            None => self.len.store(0, Ordering::Release),
        }
    }

    fn get(&self) -> Option<&'static str> {
        let ptr = self.ptr.load(Ordering::Acquire);
        if ptr.is_null() {
            return None;
        }
        let len = self.len.load(Ordering::Acquire);
        // SAFETY: `ptr`/`len` came from one `&'static str` in `set`, which
        // publishes the length before the pointer.
        let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
        core::str::from_utf8(bytes).ok()
    }
}

// Process-wide, as the environment is. A unit-test build keeps them per
// THREAD instead: `cargo test` runs the crate's tests on parallel threads, and
// one test's override must not rename a node another test builds.
#[cfg(not(test))]
static NAME: Slot = Slot::new();
#[cfg(not(test))]
static NAMESPACE: Slot = Slot::new();
/// 0 = not overridden, 1 = client, 2 = peer.
#[cfg(not(test))]
static MODE: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
std::thread_local! {
    static NAME_T: &'static Slot = std::boxed::Box::leak(std::boxed::Box::new(Slot::new()));
    static NAMESPACE_T: &'static Slot = std::boxed::Box::leak(std::boxed::Box::new(Slot::new()));
    static MODE_T: &'static AtomicU8 = std::boxed::Box::leak(std::boxed::Box::new(AtomicU8::new(0)));
}

#[cfg(not(test))]
fn name_slot() -> &'static Slot {
    &NAME
}
#[cfg(not(test))]
fn namespace_slot() -> &'static Slot {
    &NAMESPACE
}
#[cfg(not(test))]
fn mode_slot() -> &'static AtomicU8 {
    &MODE
}
#[cfg(test)]
fn name_slot() -> &'static Slot {
    NAME_T.with(|s| *s)
}
#[cfg(test)]
fn namespace_slot() -> &'static Slot {
    NAMESPACE_T.with(|s| *s)
}
#[cfg(test)]
fn mode_slot() -> &'static AtomicU8 {
    MODE_T.with(|s| *s)
}

/// Record the environment's node identity: `NROS_NODE_NAME` and
/// `NROS_NODE_NAMESPACE`, `None` when unset (or empty: an empty value is not a
/// declaration). Called by the hosted edge every time it reads the
/// environment.
// Empty is unset: issue 0794.
pub fn set_identity(node_name: Option<&'static str>, namespace: Option<&'static str>) {
    name_slot().set(node_name.filter(|s| !s.is_empty()));
    namespace_slot().set(namespace.filter(|s| !s.is_empty()));
}

/// Record the environment's session mode (`NROS_SESSION_MODE`), `None` when
/// unset.
pub fn set_session_mode(mode: Option<SessionMode>) {
    mode_slot().store(
        match mode {
            None => 0,
            Some(SessionMode::Client) => 1,
            Some(SessionMode::Peer) => 2,
        },
        Ordering::Release,
    );
}

/// The environment's node name, when it set one.
pub fn node_name_override() -> Option<&'static str> {
    name_slot().get()
}

/// The environment's namespace, when it set one.
pub fn namespace_override() -> Option<&'static str> {
    namespace_slot().get()
}

/// The environment's session mode, when it set one.
pub fn session_mode() -> Option<SessionMode> {
    match mode_slot().load(Ordering::Acquire) {
        1 => Some(SessionMode::Client),
        2 => Some(SessionMode::Peer),
        _ => None,
    }
}

/// The name a node `declared` as goes by: the environment's, when it set one.
pub fn node_name(declared: &str) -> &str {
    node_name_override().unwrap_or(declared)
}

/// The namespace a node `declared` lands in: the environment's, when it set
/// one.
pub fn namespace(declared: &str) -> &str {
    namespace_override().unwrap_or(declared)
}

/// Whether two node identities name the same node once the environment's
/// override is applied to both. An empty namespace is the root on either side.
///
/// The one comparison a table keyed by a DECLARED identity uses: its rows were
/// written for the launch's `talker`, and the node it is asked about may come
/// in under the environment's name or the declared one.
pub fn same_node(a_name: &str, a_ns: &str, b_name: &str, b_ns: &str) -> bool {
    let a_ns = if a_ns.is_empty() { "/" } else { a_ns };
    let b_ns = if b_ns.is_empty() { "/" } else { b_ns };
    node_name(a_name) == node_name(b_name) && namespace(a_ns) == namespace(b_ns)
}

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_keeps_what_the_node_declared_and_a_set_value_replaces_it() {
        let _l = test_lock();
        set_identity(None, None);
        assert_eq!(node_name("talker"), "talker");
        assert_eq!(namespace("/"), "/");
        set_identity(Some("renamed"), Some("/moved"));
        assert_eq!(node_name("talker"), "renamed");
        assert_eq!(namespace("/"), "/moved");
        // Idempotent: a value that already went through the override maps to
        // itself, which is what lets a declared-keyed table compare both sides.
        assert_eq!(node_name(node_name("talker")), node_name("talker"));
        // Empty is not a declaration (issue 0794).
        set_identity(Some(""), Some(""));
        assert_eq!(node_name("talker"), "talker");
        assert_eq!(namespace("/ns"), "/ns");
        set_identity(None, None);
    }

    #[test]
    fn the_session_mode_is_recorded_only_when_the_environment_set_it() {
        let _l = test_lock();
        set_session_mode(None);
        assert_eq!(session_mode(), None);
        set_session_mode(Some(SessionMode::Peer));
        assert_eq!(session_mode(), Some(SessionMode::Peer));
        set_session_mode(Some(SessionMode::Client));
        assert_eq!(session_mode(), Some(SessionMode::Client));
        set_session_mode(None);
    }
}
