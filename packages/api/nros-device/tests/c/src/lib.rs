//! A worker port written in C (`fake_adapter.c`), for `nros-device`'s
//! acceptance test: a Rust component drives it through a stage the way it
//! drives a board's adapter.
//!
//! The crate holds no Rust code. Linking it brings in the compiled adapter and
//! its operation table, `nros_device_fake_adapter_ops`, which the test
//! declares and opens with `WorkerHandle::from_c`. The adapter signals with
//! `nros_completion_signal`, defined by `nros-node`, which this crate depends
//! on so the linker sees the adapter first.

#![no_std]
#![forbid(unsafe_code)]

extern crate nros_node as _;
