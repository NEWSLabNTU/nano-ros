//! The RAM an image needs AT LEAST, from the bytes its descriptor states
//! (RFC-0135 D8, ruled 2026-11-26).
//!
//! A descriptor states counts, and a handful of facts in bytes. Turning the
//! counts into bytes would take a cost model of every pool, which would drift
//! from the real link; the ruling is that the pre-build check uses only what
//! is stated in bytes, as a LOWER bound ("needs at least N"), and the exact
//! figure comes from the linked image's size report against the same budget.
//!
//! Only a [`Fact::Stated`] contributes. An absent or refused fact adds
//! nothing, which keeps the sum a floor: it can only under-count.
//!
//! The executor's backing is not here: the descriptor states the counts it is
//! sized from, not its bytes, so it joins the sum only once a descriptor
//! states it.
//!
//! The heap is the one part that is NAMED when it does not count
//! ([`RamFloor::unstated`]). On a Zephyr board without an MMU an unstated heap
//! is the RAM the link leaves free, so its size exists only after the link,
//! and a sum printed without saying so reads as the image's whole RAM need
//! (phase-593 W3). [`RamFloor::describe`] is the one spelling of the sum, and
//! it always carries the missing heap with the descriptor's reason.

use crate::{
    SizingDescriptor, fact::Fact, transient_local_publishers, transient_local_retain_bytes,
    transient_local_retain_depth,
};

/// The stated part of an image's RAM, and what it is made of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RamFloor {
    /// Each stated contribution: what it is, and its bytes. Zero rows are
    /// left out.
    pub parts: Vec<(&'static str, usize)>,
    /// What the sum leaves out, and why: the heap when the descriptor does not
    /// state it, with the descriptor's refusal reason (or "not stated").
    pub unstated: Vec<(&'static str, String)>,
}

impl RamFloor {
    /// The sum of the parts.
    #[must_use]
    pub fn total(&self) -> usize {
        self.parts.iter().map(|(_, b)| b).sum()
    }

    /// The sum with its parts, and what it leaves out:
    /// `"65536 bytes (sched task stacks 65536); not counted: heap (<why>)"`.
    /// The one spelling of the floor, so no reader prints a bare total that
    /// silently omits the heap.
    #[must_use]
    pub fn describe(&self) -> String {
        let parts = self
            .parts
            .iter()
            .map(|(what, b)| format!("{what} {b}"))
            .collect::<Vec<_>>()
            .join(" + ");
        let mut out = format!("{} bytes ({parts})", self.total());
        for (what, why) in &self.unstated {
            out.push_str(&format!("; not counted: {what} ({why})"));
        }
        out
    }
}

/// The bytes `desc` states the image's RAM holds:
///
/// - the stacks of the sched tasks its entry spawns
///   (`spawned_sched_task_stack_bytes`);
/// - the heap it is configured with (`[target] heap_budget_bytes`);
/// - the transient-local retention rings: one per such publisher, each
///   `retain depth x slot bytes`.
#[must_use]
pub fn stated_ram_floor(desc: &SizingDescriptor) -> RamFloor {
    let mut parts = Vec::new();
    let mut push = |what, f: Fact<usize>| {
        if let Fact::Stated(b) = f
            && b > 0
        {
            parts.push((what, b));
        }
    };
    push(
        "sched task stacks",
        desc.image.spawned_sched_task_stack_bytes(),
    );
    let heap = desc.target.heap_budget_bytes();
    let unstated = match &heap {
        Fact::Stated(_) => Vec::new(),
        Fact::Refused(why) => vec![("heap", why.clone())],
        Fact::Absent => vec![("heap", "not stated".to_string())],
    };
    push("heap", heap);
    if let (Fact::Stated(n), Fact::Stated(slot), Fact::Stated(depth)) = (
        transient_local_publishers(desc),
        transient_local_retain_bytes(desc),
        transient_local_retain_depth(desc),
    ) {
        push(
            "transient-local retention",
            Fact::Stated(n.saturating_mul(slot).saturating_mul(depth.max(1))),
        );
    }
    RamFloor { parts, unstated }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{Basis, Status};

    #[test]
    fn only_stated_bytes_count() {
        let mut d = SizingDescriptor::new("talker", Status::Derived, Basis::Contract);
        let empty = stated_ram_floor(&d);
        assert!(empty.parts.is_empty());
        assert_eq!(empty.unstated, vec![("heap", "not stated".to_string())]);
        d.image.set_spawned_sched_task_stack_bytes(Some(4096));
        d.target = crate::Target::new(Some(4), Some(8), Some(65536));
        let f = stated_ram_floor(&d);
        assert_eq!(f.parts, vec![("sched task stacks", 4096), ("heap", 65536)]);
        assert_eq!(f.total(), 69632);
        assert!(f.unstated.is_empty());
    }

    /// A Zephyr rest-of-RAM image: the board states no heap, so the descriptor
    /// refuses it. The floor never comes out as a bare sum -- the heap is named
    /// as not counted, with the reason.
    #[test]
    fn an_unstated_heap_is_named_not_dropped() {
        let mut d = SizingDescriptor::new("talker", Status::Derived, Basis::Contract);
        d.image.set_spawned_sched_task_stack_bytes(Some(4096));
        d.target = crate::Target::new(Some(4), Some(8), None);
        d.target.refuse(
            "heap_budget_bytes",
            "the link decides it; run `just mem-report <elf>`",
        );
        let f = stated_ram_floor(&d);
        assert_eq!(f.parts, vec![("sched task stacks", 4096)]);
        assert_eq!(
            f.unstated,
            vec![(
                "heap",
                "the link decides it; run `just mem-report <elf>`".to_string()
            )]
        );
        assert_eq!(
            f.describe(),
            "4096 bytes (sched task stacks 4096); not counted: heap (the link decides it; run \
             `just mem-report <elf>`)"
        );

        // An older descriptor with no `[target]` heap at all: still named.
        d.target = crate::Target::new(Some(4), Some(8), None);
        assert_eq!(
            stated_ram_floor(&d).unstated,
            vec![("heap", "not stated".to_string())]
        );
    }
}
