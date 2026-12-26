//! Compiles `fake_adapter.c` against the committed port header.

fn main() {
    println!("cargo:rerun-if-changed=fake_adapter.c");
    println!("cargo:rerun-if-changed=../../../../core/nros-rmw-abi/include/nros/device_port.h");
    nros_cc_flags::compile_commands::compile(
        nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
            &mut cc::Build::new(),
        ))
        .file("fake_adapter.c")
        .include("../../../../core/nros-rmw-abi/include")
        .warnings(true)
        .extra_warnings(true),
        "nros_device_fake_adapter",
    );
    // Every file the compile opened (its `-MMD` depfile), headers included.
    nros_cc_flags::header_deps::emit_header_deps(std::path::Path::new(
        &std::env::var("OUT_DIR").expect("OUT_DIR"),
    ));
}
