//! Node source metadata, recorded without opening middleware.
//!
//! Three modules, and the rule that they live once:
//!
//! - [`node_metadata`]: the schema (`NodeMetadata`, `EntityMetadata`, ...)
//!   and the emitter that serialises it;
//! - `metadata_mode` (feature `metadata-mode`): the process-global recorder
//!   the non-Rust adapters feed;
//! - [`census_hooks`]: the executor-side entities the recording backend
//!   cannot see, called by every language's node API.
//!
//! The `nros` facade re-exports all three at their old paths, so
//! `nros::node_metadata` and friends are unchanged for callers. The recording
//! RMW backend (`nros-rmw-metadata`) depends on this crate directly, which is
//! what lets it sit below the facade in the layer map (GL-0016).

#![no_std]

#[cfg(test)]
extern crate std;

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(all(feature = "metadata-mode", not(feature = "alloc")))]
compile_error!(
    "`metadata-mode` records into a heap-allocated global: add \"alloc\" to this crate's features"
);

// The names the moved modules reach through `crate::`, from the crates that
// own them (the facade re-exports the same items).
pub(crate) use nros_core::heapless;
#[cfg(all(test, feature = "metadata-mode"))]
pub(crate) use nros_params::ParameterDescriptor;
pub(crate) use nros_params::{ParameterType, ParameterValue};
pub(crate) use nros_rmw::QoSProfile;
#[cfg(feature = "alloc")]
pub(crate) use nros_rmw::{
    QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy,
};

#[doc(hidden)]
pub mod census_hooks;
#[cfg(feature = "metadata-mode")]
pub mod metadata_mode;
pub mod node_metadata;

/// The presets the tests name (`nros::qos` in the facade).
#[cfg(test)]
pub(crate) mod qos {
    use crate::QoSProfile;

    pub const DEFAULT: QoSProfile = QoSProfile::QOS_PROFILE_DEFAULT;
}
