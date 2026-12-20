//! Which receive payload class a subscription's hint routes to, and the
//! build-time check of every stated bound against the classes an image was
//! built with.
//!
//! Dependency-free on purpose: the shim uses it at `create_subscription`, and
//! `build.rs` compiles this same file (`#[path]`) to refuse, at build time, a
//! configuration the runtime would refuse at boot as
//! `SubscriberCreationFailed`, which crosses the C ABI as `rmw_ret error` with
//! nothing left to say which class was missing. One rule, two callers, so the
//! build and the runtime cannot disagree about a route.

// GitHub #7310.

/// Which payload class a receive hint goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PayloadRoute {
    Small,
    Large,
    /// No class in the image holds the hint.
    Refuse,
}

/// Route `hint` to a class whose block HOLDS it, preferring the small class
/// up to its ceiling, then the large class, then the small block if it is the
/// bigger one; refuse only when no block holds it.
///
/// Routing used to send every hint above the small ceiling to
/// the large class whether or not the large block could hold it. An image may
/// raise the small block past the large one (the large-message probe's is
/// 4195328 B against 16384 B), and a hint between the two then got a 16 KiB
/// block: the create succeeded and every sample was dropped at the transport
/// with no error. An earlier fix closed the same defect only for the case where
/// the large block is the bigger one. A pure function of the class
/// geometry, so a test can state either shape without a special build.
// GitHub #6990; phase-403 W4 was the earlier fix.
pub(crate) const fn route_payload_class(
    hint: usize,
    small_ceiling: usize,
    small_size: usize,
    large_size: usize,
    large_count: usize,
) -> PayloadRoute {
    if hint <= small_ceiling && hint <= small_size {
        PayloadRoute::Small
    } else if large_count > 0 && hint <= large_size {
        PayloadRoute::Large
    } else if hint <= small_size {
        PayloadRoute::Small
    } else {
        PayloadRoute::Refuse
    }
}

/// The receive classes one image was built with.
// Used by `build.rs` (which compiles this file) and the tests, not the shim.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClassGeometry {
    /// The largest hint the small class takes first (`min(threshold, small)`).
    pub(crate) small_ceiling: usize,
    /// The small class's block size.
    pub(crate) small_size: usize,
    /// The large class's block size.
    pub(crate) large_size: usize,
    /// How many large blocks there are (0: no large class).
    pub(crate) large_count: usize,
}

/// Why the subscriptions an image declares cannot all be created.
// Used by `build.rs` (which compiles this file) and the tests, not the shim.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassShortfall {
    /// Row `index` states `bound` bytes, which no class holds.
    NoClassHolds { index: usize, bound: usize },
    /// `needed` rows route to the large class, which has `large_count` blocks;
    /// row `index` is the first one left without a block.
    TooFewLargeBlocks {
        index: usize,
        needed: usize,
        large_count: usize,
    },
}

/// Check every stated per-subscription bound (`bounds`, in declaration order)
/// against `g`, by the rule `create_subscription` applies. `Ok` when each one
/// gets a block. Rows that state no bound are not passed in: their size is
/// unknown here, and the runtime routes them on whatever hint they carry.
// Used by `build.rs` (which compiles this file) and the tests, not the shim.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn check_stated_bounds(
    bounds: &[usize],
    g: ClassGeometry,
) -> Result<(), ClassShortfall> {
    let mut large = 0usize;
    let mut first_unserved = None;
    for (index, &bound) in bounds.iter().enumerate() {
        match route_payload_class(
            bound,
            g.small_ceiling,
            g.small_size,
            g.large_size,
            g.large_count,
        ) {
            PayloadRoute::Refuse => return Err(ClassShortfall::NoClassHolds { index, bound }),
            PayloadRoute::Large => {
                large += 1;
                if large > g.large_count && first_unserved.is_none() {
                    first_unserved = Some(index);
                }
            }
            PayloadRoute::Small => {}
        }
    }
    match first_unserved {
        Some(index) => Err(ClassShortfall::TooFewLargeBlocks {
            index,
            needed: large,
            large_count: g.large_count,
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: ClassGeometry = ClassGeometry {
        small_ceiling: 1024,
        small_size: 1024,
        large_size: 65_536,
        large_count: 1,
    };

    #[test]
    fn every_stated_bound_with_a_block_passes() {
        assert_eq!(check_stated_bounds(&[], G), Ok(()));
        assert_eq!(check_stated_bounds(&[64, 1024, 60_000], G), Ok(()));
    }

    /// L4's case: a 60000-byte bound with the large class at 0 blocks.
    #[test]
    fn a_bound_no_class_holds_is_named() {
        let no_large = ClassGeometry {
            large_count: 0,
            ..G
        };
        assert_eq!(
            check_stated_bounds(&[64, 60_000], no_large),
            Err(ClassShortfall::NoClassHolds {
                index: 1,
                bound: 60_000
            })
        );
        assert_eq!(
            check_stated_bounds(&[70_000], G),
            Err(ClassShortfall::NoClassHolds {
                index: 0,
                bound: 70_000
            })
        );
    }

    #[test]
    fn more_large_rows_than_large_blocks_names_the_first_left_over() {
        assert_eq!(
            check_stated_bounds(&[2048, 64, 4096, 8192], G),
            Err(ClassShortfall::TooFewLargeBlocks {
                index: 2,
                needed: 3,
                large_count: 1
            })
        );
    }
}
