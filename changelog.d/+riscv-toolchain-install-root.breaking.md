The riscv bare-metal toolchain is overridden with `RISCV_NONE_ELF_GCC_DIR`, an
install root (the directory holding `bin/`), and `nros locate tool
riscv-none-elf-gcc` now honours it as the builds do. `NROS_RISCV64_PREFIX` is
refused: for `NROS_RISCV64_PREFIX=/opt/x/bin/riscv64-unknown-elf`, set
`RISCV_NONE_ELF_GCC_DIR=/opt/x`.
