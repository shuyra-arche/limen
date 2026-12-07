# Memory ownership costs

The ordinary target `boot` entry emits the concrete layouts in `layout.rs`
when `LIMEN_MEMORY_MEASUREMENT` is set. This reuses the native target runner
and its original completion evidence; it does not encode byte counts as
benchmark timing samples. Build and run it independently for each declared
target and profile, and record the source revision and image hash with the
runner's evidence.

The selected `boot` invocation also executes the zero-native owner samples
in `tests/basis/nest/zero_native.rs`: C=0 and C=1, with M=P=S=A=0 and no
source, qualification, custody or effect positions. It publishes and retires
the actual logical owners, releases their initial grants, and acknowledges
their independent close duties. Each `zero-native` row sums those distinct
persistent positions only. The ordinary executor and stack remain separate
prepaid positions. With the selector absent, neither measurement body runs.

```sh
LIMEN_MEMORY_MEASUREMENT=1 cargo -Z panic-abort-tests \
  --config "target.riscv64gc-unknown-none-elf.runner=['$verify','native','--evidence-root','$evidence']" \
  test --locked --manifest-path server/verify/Cargo.toml \
  -p kernel-guest --target riscv64gc-unknown-none-elf --test boot
```

Use `x86_64-unknown-uefi` and `aarch64-unknown-uefi` for the other native
layouts, retaining their normal firmware environment. `layout,type,bytes,alignment`
records contain target `size_of` and `align_of` results. They are a catalog,
not a sum: Internal Effects are separately supplied; External Custody embeds
its Effects; Fixed has none. ContextSlot embeds its resident control and work.
LocalStorage embeds Supply, and the actual stack already pays for its local
Custody values, candidate arrays, plans and guards. Do not add those embedded
or stack-resident rows twice. Zero-capacity layouts do not imply that another
capacity has the same overhead or that a native configuration is supported.

For private field and enum layouts without changing visibility, build the
same target entry with `cargo rustc ... --test boot -- -Zprint-type-sizes`.
Retain that compiler output as measurement evidence, not as a public API or a
second storage representation.

The RV `owned-root`, x86 `nest-lifecycle` and UEFI `boot-handoff` entries use
the same environment selector to paint the unused part of their actual major
stack before running the complete original scenario. Their final `stack`
rows report the deepest changed byte only after all original assertions
complete. This is the observed touch
high-water mark for that invocation. It does not bound unexecuted branches or
bytes reserved by a frame but never touched. The live frames and a 256-byte
guard are excluded from painting. A zero remaining sentinel fails explicitly.

`turns.gdb` observes the original `begin_turn(count)` request and
`TurnParticipation::held(&self)` successful-held boundary in a Debug target
ELF. The latter is called only after every queue in the set was acquired.
Start that same guest with the native runner's recorded QEMU
arguments plus `-S -gdb unix:<socket>,server=on,wait=off`, then connect GDB to
the socket and source the script. Where sockets are unavailable, use GDB's
`target remote | <command>` with QEMU `-S -gdb stdio`, directing the guest
serial device to a separate file. Preserve the exact additional arguments,
serial stream, GDB stream and final guest exit separately. `turn-summary`
contains separate requested and successfully-held deduplicated physical lock
maxima, call counts and unavailable parameters. A nonzero unavailable count
is incomplete measurement. If argument DWARF is missing, inspect this exact
image's entry disassembly and supply the actual count expressions with
`$turn_count_expression` and `$turn_held_count_expression`. If the debugger
cannot decode a target symbol, provide that exact image's raw symbol or
address through `$turn_request_boundary` and `$turn_held_boundary`. Requested sets
include rejected acquisitions. The source role/workspace bounds remain
distinct from both observed maxima. Debugger overhead is not a timing result.

For prepaid RAM, inventory different physical positions, including each
typed owner, table/command backing, result, return, qualification and executor
stack. ELF allocatable writable sections include their zero-filled size;
PE section **VirtualSize**, not just file size, includes that storage. Count
external physical ranges separately and count their allocator metadata and
suballocated pages only within those ranges. Firmware and loader memory,
whole resident image size, writable object storage and operation stack use
are distinct scopes and must be labelled separately.
