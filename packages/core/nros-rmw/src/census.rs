//! The census executor's ceilings, in ONE place below every crate whose
//! tables a census reaches.
//!
//! A census (the host run that records what an image's code creates) opens its
//! executor at the executor's own ceilings, not at the contract-derived sizing,
//! so that a contract one entity short shows up as a named row instead of a run
//! that stops early. Every table indexed by a NODE slot that a census run
//! reaches must therefore hold at least [`MAX_NODES`] in a build that can run a
//! census, whatever the build's own node count says. Sized by the build's knob
//! alone, such a table ends early, and a slot past its end reads as unbound:
//! the census then refuses the code's later nodes and stops.
//!
//! The tables, each asserted against this constant where it is defined:
//! `nros-rmw-cffi`'s node table (under `recorder-slot`), and `nros-c`'s node
//! generation table (under `metadata-mode`). `nros::census_hooks::CENSUS_SIZING`
//! takes its node count from here.

/// Nodes a census executor binds, at most.
pub const MAX_NODES: usize = 64;
