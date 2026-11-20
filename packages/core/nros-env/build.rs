//! Publishes `<nros/env.h>`'s directory to dependents as `DEP_NROS_ENV_INCLUDE`
//! (the `links` metadata channel, as `nros-c` publishes its own headers).
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:include={dir}/include");
}
