# Processor / Protection guests

These two RV64 SBI images use the same ELF layout and machine addresses from the direct `metal-platform` dependency. The Metal image links no Server. The ordinary Server image links production `limen-server` and calls its public synchronization contracts. Both images use the repository's native completion protocol.

Build from the repository root with:

```sh
cargo build --locked --offline --manifest-path verify/Cargo.toml \
    -p processor-metal-guest -p processor-server-guest --target riscv64gc-unknown-none-elf
```

Use the [pinned QEMU version](../qemu.version), RV64 `virt`, OpenSBI, and native semihosting. Use one hart for the Metal image and two for the Server image. Completion requires status 97 and the image's `PASS processor-…-guest` receipt. Add `--release` to build the optimized images. The Verify workspace also builds the private fixtures through their own `guest-kernel` dependency.
