// Issue 2739; RFC-0140 D8; user ruling 2026-11-27 on an unstated count.

//! What `$NROS_NODE_NAME` and `$NROS_NODE_NAMESPACE` do to a node.
//!
//! Both variables are read by the hosted edge (`nros::env::try_resolve_hosted`,
//! which every Linux road reaches: Rust, C's `rclc_support_init`, C++'s
//! `nros_cpp_init`). Until this module they reached only the executor's own
//! default name, so a node named in code or by the launch file kept its name
//! and the variable was read and dropped, silently. A read whose result is
//! discarded is not allowed: a value is honoured and a mismatch is warned
//! once, or it is ignored with a notice that says where to state it.
//!
//! The rules:
//!
//! - `$NROS_NODE_NAMESPACE` applies to EVERY node of the image. A namespace
//!   does not collide, so the node count does not matter. When a node stated a
//!   different non-root namespace, one warning per process says so.
//! - `$NROS_NODE_NAME` renames the node only when the image's sizing
//!   descriptor STATES that it creates exactly one
//!   ([`crate::config::STATED_NODE_COUNT`] `== Some(1)`), warning once when the
//!   stated name differs. With two or more nodes one name cannot name them all
//!   without a collision, and with an unstated count nothing here can tell, so
//!   in both cases the variable is ignored with a once-per-process notice
//!   naming where a node's name is authored.
//!
//! The values live in process-global slots because the environment is
//! process-wide and one road (C's `rclc_node_init_default`) names its node
//! before any executor exists. They are installed once, by the edge that read
//! them; nothing on an embedded target installs anything, so there every node
//! keeps its stated identity, as before.
//!
//! Tests never touch those slots. The route tests' values are a
//! view only the thread that set them reads (`set_for_tests`): a global
//! override, serialised by a lock only those tests took, renamed a parallel
//! test's `talker` to `w0node` under load.

// Test isolation of the route view: issue 3064.
use core::cell::UnsafeCell;
#[cfg(any(test, feature = "test-hooks"))]
use portable_atomic::AtomicPtr;
use portable_atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

/// A node name or namespace is held in 64 bytes everywhere in the executor
/// (`NodeRecord`), so a longer value could never be applied.
const CAP: usize = 64;

const EMPTY: u8 = 0;
const WRITING: u8 = 1;
const READY: u8 = 2;

/// A once-install string slot: written by the one edge that reads the
/// environment, read by every node creation after it. `no_std`, no lock.
struct Slot {
    state: AtomicU8,
    len: AtomicUsize,
    buf: UnsafeCell<[u8; CAP]>,
}

// SAFETY: `buf` is written only by the thread that won the EMPTY -> WRITING
// exchange, and read only after a READY acquire load, which orders the write
// before every read. It is never written again once READY.
unsafe impl Sync for Slot {}

impl Slot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            len: AtomicUsize::new(0),
            buf: UnsafeCell::new([0; CAP]),
        }
    }

    /// First writer wins. `false` when `v` does not fit, so the caller can
    /// say the value was not applied rather than drop it silently.
    fn install(&self, v: &str) -> bool {
        if v.len() > CAP {
            return false;
        }
        if self
            .state
            .compare_exchange(EMPTY, WRITING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return true;
        }
        // SAFETY: this thread won the exchange, so it is the only writer and
        // no reader looks at `buf` until READY is published below.
        unsafe { (&mut *self.buf.get())[..v.len()].copy_from_slice(v.as_bytes()) };
        self.len.store(v.len(), Ordering::Relaxed);
        self.state.store(READY, Ordering::Release);
        true
    }

    fn get(&self) -> Option<&str> {
        if self.state.load(Ordering::Acquire) != READY {
            return None;
        }
        let len = self.len.load(Ordering::Relaxed);
        // SAFETY: READY was published after the write (see `install`), and the
        // bytes are a copy of a `&str`, so they are valid UTF-8.
        let bytes = unsafe { &(&*self.buf.get())[..len] };
        core::str::from_utf8(bytes).ok()
    }
}

static ENV_NODE_NAME: Slot = Slot::new();
static ENV_NODE_NAMESPACE: Slot = Slot::new();

static WARNED_RENAME: AtomicBool = AtomicBool::new(false);
static NOTED_NAME_IGNORED: AtomicBool = AtomicBool::new(false);
static WARNED_NAMESPACE: AtomicBool = AtomicBool::new(false);

/// What the rule reads: the environment's values and the image's stated node
/// count. Production reads the slots and the build's
/// [`crate::config::STATED_NODE_COUNT`]; a thread holding a test view reads
/// that instead.
#[derive(Clone, Copy)]
struct View {
    name: Option<&'static str>,
    namespace: Option<&'static str>,
    count: Option<usize>,
}

fn view() -> View {
    // Issue 3076: test-only, so a shipped image's `view()` is the slot reads
    // alone. The branch's indirect call through `ThreadKey` is one a static
    // stack walk cannot bound, and it never fires outside a test.
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(v) = TEST_VIEW.for_this_thread() {
        return v;
    }
    View {
        name: ENV_NODE_NAME.get(),
        namespace: ENV_NODE_NAMESPACE.get(),
        count: crate::config::STATED_NODE_COUNT,
    }
}

/// A test's identity of its own thread, as the caller computes it (the
/// address of one of its thread-locals). Never 0.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub type ThreadKey = fn() -> usize;

/// The route tests' view (issue 3064). It is read only on the thread whose
/// key is `owner`, so a test building a node on any other thread reads the
/// slots, which no test writes. The fields are written while `owner` is 0 and
/// published by the release store of `owner`; another thread never reads
/// them, because its key differs. One view at a time: its users serialise.
#[cfg(any(test, feature = "test-hooks"))]
struct TestView {
    owner: AtomicUsize,
    key: AtomicPtr<()>,
    name: StaticStr,
    namespace: StaticStr,
    count: AtomicUsize,
}

/// `count` encoding: no stated count.
#[cfg(any(test, feature = "test-hooks"))]
const VIEW_UNSTATED: usize = usize::MAX;

/// An optional `&'static str` in atomics (pointer 0 = none).
#[cfg(any(test, feature = "test-hooks"))]
struct StaticStr {
    ptr: AtomicPtr<u8>,
    len: AtomicUsize,
}

#[cfg(any(test, feature = "test-hooks"))]
impl StaticStr {
    const fn new() -> Self {
        Self {
            ptr: AtomicPtr::new(core::ptr::null_mut()),
            len: AtomicUsize::new(0),
        }
    }

    fn store(&self, v: Option<&'static str>) {
        let (p, n) = v.map_or((core::ptr::null_mut(), 0), |s| {
            (s.as_ptr().cast_mut(), s.len())
        });
        self.len.store(n, Ordering::Relaxed);
        self.ptr.store(p, Ordering::Relaxed);
    }

    fn load(&self) -> Option<&'static str> {
        let p = self.ptr.load(Ordering::Relaxed);
        if p.is_null() {
            return None;
        }
        // SAFETY: `p`/`len` were stored together from a `&'static str` by the
        // thread now reading them (`TestView` is read only by its owner).
        let bytes = unsafe { core::slice::from_raw_parts(p, self.len.load(Ordering::Relaxed)) };
        core::str::from_utf8(bytes).ok()
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl TestView {
    const fn new() -> Self {
        Self {
            owner: AtomicUsize::new(0),
            key: AtomicPtr::new(core::ptr::null_mut()),
            name: StaticStr::new(),
            namespace: StaticStr::new(),
            count: AtomicUsize::new(VIEW_UNSTATED),
        }
    }

    fn for_this_thread(&self) -> Option<View> {
        let owner = self.owner.load(Ordering::Acquire);
        if owner == 0 {
            return None;
        }
        let key = self.key.load(Ordering::Acquire);
        if key.is_null() {
            return None;
        }
        // SAFETY: `key` was stored from a `ThreadKey` in `set_for_tests`, and a
        // function pointer round-trips through a data pointer on every target
        // this crate builds for.
        let key: ThreadKey = unsafe { core::mem::transmute::<*mut (), ThreadKey>(key) };
        if key() != owner {
            return None;
        }
        let count = self.count.load(Ordering::Relaxed);
        Some(View {
            name: self.name.load(),
            namespace: self.namespace.load(),
            count: (count != VIEW_UNSTATED).then_some(count),
        })
    }
}

#[cfg(any(test, feature = "test-hooks"))]
static TEST_VIEW: TestView = TestView::new();

/// Test hook for the route tests (Rust here, C in `nros-c`): on THIS thread
/// only, as `key` identifies it, read `name` / `namespace` as if the
/// environment had them and `count` as the image's stated node count, and
/// re-arm the once-per-process messages. Every other thread keeps reading the
/// process's real slots, which a test never writes. The callers
/// serialise: one view at a time. Never called outside tests: the count of a
/// real image is a build fact, not something to set.
// Issue 3064: a global override here renamed parallel tests' nodes.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_for_tests(
    key: ThreadKey,
    name: Option<&'static str>,
    namespace: Option<&'static str>,
    count: Option<usize>,
) {
    let me = key();
    debug_assert_ne!(me, 0, "a thread key is never 0");
    TEST_VIEW.owner.store(0, Ordering::Release);
    TEST_VIEW.name.store(name);
    TEST_VIEW.namespace.store(namespace);
    TEST_VIEW
        .count
        .store(count.unwrap_or(VIEW_UNSTATED), Ordering::Relaxed);
    TEST_VIEW.key.store(key as *mut (), Ordering::Release);
    TEST_VIEW.owner.store(me, Ordering::Release);
    for f in [&WARNED_RENAME, &NOTED_NAME_IGNORED, &WARNED_NAMESPACE] {
        f.store(false, Ordering::Release);
    }
}

/// Test hook: end this test's view; its thread reads the real slots again.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn clear_for_tests() {
    TEST_VIEW.owner.store(0, Ordering::Release);
}

/// Record the environment's node name and namespace for this process.
///
/// Called by the hosted edge with what it read (`None` = unset or empty).
/// Only the first call installs a value; the environment does not change
/// under a running process, so a later executor resolves the same values.
pub fn install(node_name: Option<&str>, namespace: Option<&str>) {
    for (var, slot, value) in [
        ("NROS_NODE_NAME", &ENV_NODE_NAME, node_name),
        ("NROS_NODE_NAMESPACE", &ENV_NODE_NAMESPACE, namespace),
    ] {
        if let Some(v) = value
            && !slot.install(v)
        {
            nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "{}={} is ignored: it is longer than {} bytes, the most a node's {} holds",
                var,
                v,
                CAP,
                if var == "NROS_NODE_NAME" {
                    "name"
                } else {
                    "namespace"
                }
            );
        }
    }
}

/// Whether this process's `$NROS_NODE_NAME` renames its node: set, and the
/// image states exactly one node.
#[must_use]
pub fn renames_node() -> bool {
    let v = view();
    v.name.is_some() && v.count == Some(1)
}

/// Whether this process's `$NROS_NODE_NAMESPACE` replaces every node's
/// namespace.
#[must_use]
pub fn replaces_namespace() -> bool {
    view().namespace.is_some()
}

/// What the environment did to `$NROS_NODE_NAME`, for the notice and the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameRule {
    /// The variable is unset: the stated name stands.
    Unset,
    /// The image states one node: the variable names it.
    Renamed,
    /// The image states this many nodes (two or more, or zero): one name
    /// cannot name them all, so the variable is ignored.
    IgnoredCount(usize),
    /// The image does not state its node count: ignored.
    IgnoredUnstated,
}

/// One node's identity after the environment rung, and what decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved<'a> {
    /// The name the node is created with.
    pub name: &'a str,
    /// The namespace the node is created with.
    pub namespace: &'a str,
    /// What `$NROS_NODE_NAME` did.
    pub name_rule: NameRule,
    /// `Some(stated)` when `$NROS_NODE_NAMESPACE` replaced a node's own
    /// non-root namespace that differs from it.
    pub namespace_overrode: Option<&'a str>,
}

/// The pure rule: no globals, no logging.
#[must_use]
pub fn resolve<'a>(
    env_name: Option<&'a str>,
    env_namespace: Option<&'a str>,
    stated_count: Option<usize>,
    stated_name: &'a str,
    stated_namespace: &'a str,
) -> Resolved<'a> {
    let (name, name_rule) = match (env_name, stated_count) {
        (None, _) => (stated_name, NameRule::Unset),
        (Some(env), Some(1)) => (env, NameRule::Renamed),
        (Some(_), Some(n)) => (stated_name, NameRule::IgnoredCount(n)),
        (Some(_), None) => (stated_name, NameRule::IgnoredUnstated),
    };
    let (namespace, namespace_overrode) = match env_namespace {
        None => (stated_namespace, None),
        Some(env) => {
            let root = stated_namespace.is_empty() || stated_namespace == "/";
            let overrode = (!root && stated_namespace != env).then_some(stated_namespace);
            (env, overrode)
        }
    };
    Resolved {
        name,
        namespace,
        name_rule,
        namespace_overrode,
    }
}

/// Apply this process's environment to a node about to be created with
/// `stated_name` / `stated_namespace`, warning or noting once per process.
///
/// Every road that names a node calls this exactly where the name is fixed:
/// `NodeBuilder::build` (Rust, C++, C's `rclc_executor_node_init`) and C's
/// legacy `rclc_node_init_ex`.
#[must_use]
pub fn apply<'a>(stated_name: &'a str, stated_namespace: &'a str) -> Resolved<'a> {
    let v = view();
    let r = resolve(v.name, v.namespace, v.count, stated_name, stated_namespace);
    let logger = || nros_log::get_logger("nros");
    match r.name_rule {
        NameRule::Renamed
            if r.name != stated_name && !WARNED_RENAME.swap(true, Ordering::AcqRel) =>
        {
            nros_log::log_warn!(
                logger(),
                "NROS_NODE_NAME={} renames node `{}`, the image's only node",
                r.name,
                stated_name
            );
        }
        NameRule::IgnoredCount(n) if !NOTED_NAME_IGNORED.swap(true, Ordering::AcqRel) => {
            nros_log::log_warn!(
                logger(),
                "NROS_NODE_NAME={} is ignored: this image creates {} nodes, and one name \
                 cannot name them all. Name each node in system.toml, or with a launch remap",
                v.name.unwrap_or(""),
                n
            );
        }
        NameRule::IgnoredUnstated if !NOTED_NAME_IGNORED.swap(true, Ordering::AcqRel) => {
            nros_log::log_warn!(
                logger(),
                "NROS_NODE_NAME={} is ignored: this image does not state how many nodes it \
                 creates ([image] node_count, which `nros build` writes from the contract), \
                 so a rename could collide. Name the node in system.toml, or with a launch remap",
                v.name.unwrap_or("")
            );
        }
        _ => {}
    }
    if let Some(stated) = r.namespace_overrode
        && !WARNED_NAMESPACE.swap(true, Ordering::AcqRel)
    {
        nros_log::log_warn!(
            logger(),
            "NROS_NODE_NAMESPACE={} overrides node `{}`'s namespace `{}`",
            r.namespace,
            r.name,
            stated
        );
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_variables_keep_the_stated_identity() {
        let r = resolve(None, None, Some(1), "talker", "/ns");
        assert_eq!((r.name, r.namespace), ("talker", "/ns"));
        assert_eq!(r.name_rule, NameRule::Unset);
        assert_eq!(r.namespace_overrode, None);
    }

    #[test]
    fn one_stated_node_is_renamed() {
        let r = resolve(Some("w0node"), None, Some(1), "talker", "");
        assert_eq!(r.name, "w0node");
        assert_eq!(r.name_rule, NameRule::Renamed);
    }

    #[test]
    fn two_or_more_stated_nodes_ignore_the_name() {
        let r = resolve(Some("w0node"), None, Some(3), "talker", "");
        assert_eq!(r.name, "talker");
        assert_eq!(r.name_rule, NameRule::IgnoredCount(3));
    }

    #[test]
    fn an_unstated_count_ignores_the_name() {
        let r = resolve(Some("w0node"), None, None, "talker", "");
        assert_eq!(r.name, "talker");
        assert_eq!(r.name_rule, NameRule::IgnoredUnstated);
    }

    #[test]
    fn the_namespace_applies_whatever_the_count() {
        for count in [Some(1), Some(2), None] {
            let r = resolve(None, Some("/robot1"), count, "talker", "");
            assert_eq!(r.namespace, "/robot1", "count {count:?}");
            assert_eq!(
                r.namespace_overrode, None,
                "a root namespace overrides nothing"
            );
        }
    }

    #[test]
    fn a_differing_stated_namespace_is_reported() {
        let r = resolve(None, Some("/robot1"), None, "talker", "/fleet");
        assert_eq!(r.namespace, "/robot1");
        assert_eq!(r.namespace_overrode, Some("/fleet"));
        let same = resolve(None, Some("/robot1"), None, "talker", "/robot1");
        assert_eq!(same.namespace_overrode, None);
    }

    #[test]
    fn a_slot_installs_once_and_refuses_what_cannot_fit() {
        let s = Slot::new();
        assert_eq!(s.get(), None);
        assert!(s.install("first"));
        assert!(s.install("second"), "a later install is not an error");
        assert_eq!(s.get(), Some("first"));
        let bytes = [b'x'; CAP + 1];
        let long = core::str::from_utf8(&bytes).unwrap();
        assert!(!Slot::new().install(long));
    }
}

/// The Rust route (issue 2739 acceptance): a node created through the
/// executor, `NodeBuilder::build`, carries the environment's identity by the
/// rule. Gated like `node.rs`'s builder tests: `MockSession` is the backend.
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod route_tests {
    extern crate std;
    use super::{clear_for_tests, set_for_tests};
    use crate::{executor::Executor, mock::MockSession};
    use std::sync::{Mutex, MutexGuard};

    /// This thread's key for `set_for_tests`: the address of a thread-local,
    /// distinct for every live thread. nros-c's route tests spell the same.
    fn thread_key() -> usize {
        std::thread_local!(static K: u8 = const { 0 });
        K.with(|k| core::ptr::from_ref(k) as usize)
    }

    /// The view is read only by the thread that set it (issue 3064), so no
    /// other test sees it; these tests still take turns, because there is
    /// one view.
    static LOCK: Mutex<()> = Mutex::new(());

    struct Env(#[allow(dead_code)] MutexGuard<'static, ()>);
    impl Env {
        fn set(name: Option<&'static str>, ns: Option<&'static str>, count: Option<usize>) -> Self {
            let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            set_for_tests(thread_key, name, ns, count);
            Env(g)
        }
    }
    impl Drop for Env {
        fn drop(&mut self) {
            clear_for_tests();
        }
    }

    fn identity(
        exec: &Executor,
        id: crate::executor::NodeId,
    ) -> (std::string::String, std::string::String) {
        let r = exec.node(id).expect("node");
        (r.name.as_str().into(), r.namespace.as_str().into())
    }

    #[test]
    fn one_stated_node_takes_the_env_name() {
        let _e = Env::set(Some("w0node"), None, Some(1));
        let mut exec: Executor = Executor::from_session(MockSession::new());
        let id = exec.node_builder("talker").build().expect("node");
        assert_eq!(identity(&exec, id).0, "w0node");
    }

    #[test]
    fn two_stated_nodes_keep_their_names() {
        let _e = Env::set(Some("w0node"), None, Some(2));
        let mut exec: Executor = Executor::from_session(MockSession::new());
        let a = exec.node_builder("talker").build().expect("node");
        let b = exec.node_builder("listener").build().expect("node");
        assert_eq!(identity(&exec, a).0, "talker");
        assert_eq!(identity(&exec, b).0, "listener");
    }

    #[test]
    fn an_unstated_count_keeps_the_name() {
        let _e = Env::set(Some("w0node"), None, None);
        let mut exec: Executor = Executor::from_session(MockSession::new());
        let id = exec.node_builder("talker").build().expect("node");
        assert_eq!(identity(&exec, id).0, "talker");
    }

    #[test]
    fn the_env_namespace_reaches_a_node_with_its_own() {
        let _e = Env::set(None, Some("/w0ns2"), Some(2));
        let mut exec: Executor = Executor::from_session(MockSession::new());
        let a = exec
            .node_builder("talker")
            .namespace("/fleet")
            .build()
            .expect("node");
        let b = exec.node_builder("listener").build().expect("node");
        assert_eq!(identity(&exec, a), ("talker".into(), "/w0ns2".into()));
        assert_eq!(identity(&exec, b), ("listener".into(), "/w0ns2".into()));
    }

    /// A launch rule is keyed by the STATED identity, so it still applies to a
    /// node the environment renamed and re-namespaced.
    #[test]
    fn a_launch_remap_keyed_by_the_stated_identity_still_applies() {
        let _e = Env::set(Some("w0node"), Some("/w0ns2"), Some(1));
        let mut exec: Executor = Executor::from_session(MockSession::new());
        if exec
            .declare_remap("talker", "/", "chatter", "/remapped")
            .is_err()
        {
            // A build with no runtime remap table has nothing to check here.
            return;
        }
        let id = exec.node_builder("talker").build().expect("node");
        assert_eq!(identity(&exec, id), ("w0node".into(), "/w0ns2".into()));
        let r = exec
            .resolve_entity_name_on(Some(id), "chatter")
            .expect("resolve");
        assert_eq!(r.as_str(), "/remapped");
    }

    /// Issue 3064: a node built on another thread while a route test holds its
    /// view keeps its stated identity, and neither rule reads the view there.
    /// The writer's own node proves the view was live the whole time.
    #[test]
    fn a_route_view_is_invisible_to_a_node_built_on_another_thread() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        const ROUNDS: usize = 2000;
        let stop = Arc::new(AtomicBool::new(false));
        let rounds = Arc::new(AtomicUsize::new(0));
        let writer = {
            let (stop, rounds) = (stop.clone(), rounds.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let _e = Env::set(Some("w0node"), Some("/w0ns2"), Some(1));
                    let mut exec: Executor = Executor::from_session(MockSession::new());
                    let id = exec.node_builder("talker").build().expect("node");
                    assert_eq!(identity(&exec, id), ("w0node".into(), "/w0ns2".into()));
                    rounds.fetch_add(1, Ordering::AcqRel);
                }
            })
        };
        let mut built = 0;
        // A writer that panicked stops counting: stop and let `join` report it.
        while (built < ROUNDS || rounds.load(Ordering::Acquire) < ROUNDS) && !writer.is_finished() {
            assert!(
                !super::renames_node(),
                "round {built}: another thread's view renamed"
            );
            assert!(
                !super::replaces_namespace(),
                "round {built}: another thread's view replaced the namespace"
            );
            let mut exec: Executor = Executor::from_session(MockSession::new());
            let id = exec.node_builder("talker").build().expect("node");
            let (name, ns) = identity(&exec, id);
            assert_eq!(
                name, "talker",
                "round {built}: renamed by another thread's view"
            );
            assert_ne!(
                ns, "/w0ns2",
                "round {built}: re-namespaced by another thread's view"
            );
            built += 1;
        }
        stop.store(true, Ordering::Release);
        writer.join().expect("the writer's own node took the view");
    }
}
