// Issue 3025.
//! The per-class component instance store.
//!
//! Both language roads that keep one per package -- Rust's `nros::node!`
//! (`ComponentSlotStorage`, `NROS_RUNTIME_MAX_CLASS_INSTANCES`) and C's
//! `RCLC_C_COMPONENT` (`RCLC_C_COMPONENT_MAX_INSTANCES`) -- size it from ONE
//! rule here, so the two cannot price the same launch tree differently.
//!
//! The count is how many nodes of a package the launch tree starts. It is a
//! DEFAULT: a stated value wins, as everywhere in the knob ladder. But a stated
//! value BELOW the count is not a smaller pool, it is an image that cannot
//! boot -- the instance past the cap is refused at registration -- so it is
//! refused at build time instead, naming the knob and the count.

/// The builtin, for an image whose descriptor states no count (no model was
/// seen). The same 2 on both roads.
pub const BUILTIN: usize = 2;

/// The cap to build with: the stated value when there is one, else the
/// counted one, else [`BUILTIN`]. Never below one slot.
///
/// `Err` when a stated value is below the count: the message names the knob,
/// what was stated and what the launch tree needs.
pub fn resolve(stated: Option<usize>, counted: Option<usize>, knob: &str) -> Result<usize, String> {
    match (stated, counted) {
        (Some(s), Some(c)) if s < c => Err(format!(
            "{knob} is stated as {s}, but this image's launch tree starts {c} nodes of one \
             component package, so the node past {s} could never register. Raise {knob} to \
             at least {c}, or leave it unset and it is derived."
        )),
        (Some(s), _) => Ok(s.max(1)),
        (None, Some(c)) => Ok(c.max(1)),
        (None, None) => Ok(BUILTIN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: &str = "NROS_RUNTIME_MAX_CLASS_INSTANCES";

    #[test]
    fn the_count_sizes_the_store_when_nothing_is_stated() {
        assert_eq!(resolve(None, Some(3), K), Ok(3));
    }

    #[test]
    fn no_count_keeps_the_builtin() {
        assert_eq!(resolve(None, None, K), Ok(BUILTIN));
    }

    #[test]
    fn a_stated_value_at_or_above_the_count_wins() {
        assert_eq!(resolve(Some(3), Some(3), K), Ok(3));
        assert_eq!(resolve(Some(5), Some(3), K), Ok(5));
        assert_eq!(resolve(Some(4), None, K), Ok(4));
    }

    #[test]
    fn a_stated_value_below_the_count_is_refused_naming_both() {
        let e = resolve(Some(2), Some(3), K).unwrap_err();
        assert!(
            e.contains(K) && e.contains("stated as 2") && e.contains("starts 3"),
            "{e}"
        );
    }

    #[test]
    fn a_store_is_never_sized_below_one_slot() {
        assert_eq!(resolve(Some(0), None, K), Ok(1));
        assert_eq!(resolve(None, Some(0), K), Ok(1));
    }
}
