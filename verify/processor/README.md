# Independent Processor images

These binaries retain independent entries and ordered assertions. The Server
images link production `limen-server`; the RV64 Metal image links only Metal
and verification support. Their sources live in each Package's `tests/`
directory and are selected as explicit binaries with `cargo run`.

| Package / binary | Target | Processors | Contract |
| --- | --- | ---: | --- |
| `processor-metal-guest` | `riscv64gc-unknown-none-elf` | 1 | Native frame switch, interrupt protection and capture, original terminal stack |
| `processor-server-guest` | `riscv64gc-unknown-none-elf` | 2 | Production Major / Minor admission, local synchronization, MCS prefix retirement and joint updates |
| `processor-uefi-guest` | `aarch64-unknown-uefi` | 1 | Production Major, retained firmware descriptions and local synchronization |
| `processor-uefi-guest` | `x86_64-unknown-uefi` | 1 | Production Major, retained firmware descriptions and local synchronization |

Each binary declares its machine through `guest-support`. The RV64 binaries
keep the direct Platform's ELF layout, addresses and entry; their separate
linker fragment retains only the `.testenv` declaration. The UEFI binary
retains its own firmware entry and keeps the same declaration in PE/COFF.
The existing [Native runner](../runner/README.md) reads that declaration,
prepares the selected firmware and records the original execution and process
settlement. Completion requires exit 97 and settled child processes. Panic,
ordinary shutdown and reset do not pass; a deadline is a timeout and
incomplete evidence is inconclusive. Serial `PASS` text remains diagnostic.

Install the [pinned QEMU version](../qemu.version), selected Rust target and
firmware, then run from the repository root with a fresh evidence path:

```sh
CARGO_PROFILE_DEV_PANIC=unwind cargo build --locked --manifest-path verify/Cargo.toml \
    -p kernel-verification --target x86_64-unknown-linux-gnu
runner="$PWD/verify/target/x86_64-unknown-linux-gnu/debug/verify"
target=riscv64gc-unknown-none-elf
config="target.$target.runner=['$runner','native','--evidence-root','/tmp/limen-processor-server-debug']"
cargo --config "$config" run --locked --manifest-path verify/Cargo.toml \
    -p processor-server-guest --bin processor-server-guest --target "$target"
```

Select the Package, binary and target from the table for another image.
Add `--release` for an optimized image and choose a fresh evidence path for
each attempt. The shared runner supplies the original 45-second execution
budget; no Image-specific timeout or console success parser is used.

Target CI executes the Server image in all six architecture/profile jobs
and the Metal image in the two RV64 jobs. Each stage depends only on the
prepared runner, so a failure does not suppress the other independent stage.
The artifact retains Cargo logs and stage outcomes under `.integration/stages/`,
with per-image native receipts under `.integration/processor-image/` and
`.integration/processor-metal/`. A build or skipped stage alone is not a
runtime result. The RV64 Server's original material and parked minor remain
resident until QEMU terminates; process settlement does not claim their
individual reclamation or physical-board coverage.
