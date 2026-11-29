//! The session mode the process environment chose, applied where the
//! statement lives.
//!
//! `NROS_SESSION_MODE` is a RESPECT row: on a process with an environment, a
//! set variable wins over what the image states. That statement is not in the
//! boot config this crate resolves: the session MODE is stated in the
//! middleware file (`rmw/zenoh.json5`'s `mode`), which the build bakes into the
//! session properties ([`crate::executor::session_props`]).
//!
//! So the hosted edge (`nros::env`, the one reader) records what the
//! environment said here, and the session open drops the baked `mode` property
//! when the environment chose the mode
//! ([`crate::executor::session_props::with_session_properties`]).
//!
//! The node identity rows (`NROS_NODE_NAME`, `NROS_NODE_NAMESPACE`) are not
//! here: [`crate::executor::env_identity`] holds them and applies its own rule
//! where a node is created.
//!
//! Nothing sets this on a target with no environment, so there it answers "not
//! overridden" and the session keeps its file's mode.

// RFC-0140 D9 (the row), D11 (the one reader sets it); the identity rows
// moved to env_identity for issue 2739.

use nros_rmw::SessionMode;
use portable_atomic::{AtomicU8, Ordering};

#[cfg(not(test))]
static MODE: AtomicU8 = AtomicU8::new(0);

// Each test thread has its own slot, so tests that set the mode do not race.
#[cfg(test)]
std::thread_local! {
    static MODE_T: &'static AtomicU8 = std::boxed::Box::leak(std::boxed::Box::new(AtomicU8::new(0)));
}

#[cfg(not(test))]
fn mode_slot() -> &'static AtomicU8 {
    &MODE
}

#[cfg(test)]
fn mode_slot() -> &'static AtomicU8 {
    MODE_T.with(|s| *s)
}

/// Record the session mode the environment set (`None` when unset). Called
/// once by the hosted edge (`nros::env`).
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

/// The session mode the environment set, or `None` when it set none.
#[must_use]
pub fn session_mode() -> Option<SessionMode> {
    match mode_slot().load(Ordering::Acquire) {
        1 => Some(SessionMode::Client),
        2 => Some(SessionMode::Peer),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_mode_is_recorded_only_when_the_environment_set_it() {
        set_session_mode(None);
        assert_eq!(session_mode(), None);
        set_session_mode(Some(SessionMode::Peer));
        assert_eq!(session_mode(), Some(SessionMode::Peer));
        set_session_mode(Some(SessionMode::Client));
        assert_eq!(session_mode(), Some(SessionMode::Client));
        set_session_mode(None);
    }
}
