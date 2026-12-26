//! Hands this crate's resolved features to its direct dependents.
//!
//! The size probe that sizes the C and C++ opaque buffers builds `nros` in a
//! nested cargo and has to reproduce the features this crate was built with in
//! the build that links it. Those include features some OTHER crate in the
//! graph enabled, which no consumer's own feature list shows. Cargo tells a
//! crate its unified features only in its own build script, and `links`
//! metadata is how a build script hands a fact to its direct dependents: here
//! `DEP_NROS_METADATA_FEATURES`, which `nros`'s build script reads.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Hand this crate's resolved features to its direct dependents as `links`
    // metadata (`DEP_<LINKS>_FEATURES`). `nros`'s build script passes them on
    // to the size probe, which has to build this crate with the features the
    // linked build unified, not only those its consumer named.
    {
        let mut features: Vec<String> = std::env::vars()
            .filter(|(_, v)| v == "1")
            .filter_map(|(k, _)| {
                k.strip_prefix("CARGO_FEATURE_")
                    .map(str::to_ascii_lowercase)
            })
            .collect();
        features.sort();
        println!("cargo:features={}", features.join(","));
    }
}
