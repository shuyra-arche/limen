# Evidence and costs

[Method](README.md) · [Operation checks](operations.md) · [Test index](witnesses.md) · [Measured layouts](layouts.csv)

## Storage

The [layout data](layouts.csv) pairs 184 public values and supply shapes
on each of three Release targets. On **each target**, 116 pairs shrank,
67 stayed the same size and one grew. Alignment did not change in these
pairs. The table includes multiple capacities and nested values. Adding
the column would count some storage several times.

| Value or supplied capacity | Before, bytes | After, bytes |
| --- | ---: | ---: |
| Flat storage | 264 | 200 |
| Flat retirement | 288 | 136 |
| Slot request | 304 | 144 |
| Maintenance request | 272 | 152 |
| Two-sided copy | 792 | 488 |
| Conversion with 32 positions | 9,096 | 2,920 |
| Content storage with 32 positions | 6,144 | 3,840 |
| Recovery window | 56 | 72 |
| Nest storage | 456 | 416 |
| View storage with 32 positions | 32,512 | 14,592 |
| Recovery requests with 32 positions | 13,568 | 6,656 |
| Fault queue with 16 messages and 16 routes | 4,864 | 2,688 |
| One prepaid period | 176 | 96 |

The recovery window owns the complete Flat identity and page coordinates
instead of borrowing the original Flat. This costs 16 bytes. The only
target-dependent pair in the sample is `internal::DeckSlot`. It falls by
984 bytes from 1,936 on RV64, 2,032 on x86_64 and 2,016 on AArch64.

Smaller aggregate types can contain larger private records. In the RV64
compiler output the recovery state grew by 24 bytes, the Flat content source
by 16, the Cell table record by 8 and the Pend root by 8. The same output
shows the slot record shrinking from 184 to 136, Memo from 144 to 64 and
View from 968 to 440. The size of one type says nothing about the number
of live instances or the timing of a reservation.

### How to repeat the layout comparison

Use the repository toolchain at both revisions. Build `limen-server` with
`cargo rustc --locked -p limen-server --lib --release --target "$target" -- -Zprint-type-sizes -Zemit-stack-sizes --emit=asm,obj`.
Use `riscv64gc-unknown-none-elf`, `x86_64-unknown-uefi` and
`aarch64-unknown-uefi` separately. Preserve each build's metadata.

The CSV names are relative to `limen_server::basis` except `internal`, which
means `limen_server::cross::custody::internal`. Use each side's type in a
`no_std` library with an exported constant array of `core::mem::size_of`
and `align_of` values. Compile against the matching target's Server metadata
with `rustc --emit=llvm-ir --target "$target" -Cpanic=abort` and read the
constant initializer. For the unsized `SharedAssociations` measure the
supplied slice with `size_of_val` and `align_of_val` for N entries. Its
element name in the CSV describes the private element. Rust can infer it
from `&[const { None }; N]` coerced to `&internal::SharedAssociations`.

## Stack evidence

The RV64 Release Server object reports 2,202 static frames at baseline and
2,218 after the change. The largest falls from 12,080 to 11,360 bytes.
Frames of at least 4,096 bytes fall from 14 to 9. Some individual frames
grow. In external custody `advance_view` grows from 544 to 2,624 bytes
and `project_audience` from 1,392 to 2,048. Code previously emitted in
separate helpers can move into a caller.

These counts use the ELF object's `.stack_sizes` records. A separately
emitted assembly listing differs by 16 bytes for `prepare_leaf_range` on
both revisions. The object supplies the figures above. A single frame
excludes descendants, interrupts and stack switches. Measure the guest
paths independently before drawing a conclusion about stack headroom.

## Rechecking the decisions

- Run `RUSTFLAGS=-Dwarnings cargo test --locked -p limen-server` for the
  public boundary and host owner tests. The reviewed source passed 444
  tests here. The broader workspace run includes these cases. Do not add the
  two totals.
- Run `bash server/tests/entry/boot/contracts.sh` with each target from
  the layout list. In addition to the accepted fixture and the 30 single-case
  rejection cases, the [relationship contracts](../../server/tests/basis/relations.rs)
  check 45 groups with 158 expected diagnostics per target. These checks
  count the exact error code per group, so unrelated compilation failures
  cannot satisfy the expectation.
- Run the [Target workflow](../../.github/workflows/target.yml) in both
  profiles on each architecture. Inspect the guest verdict, image purpose
  and linked routine for each serial assertion. The runner deliberately
  rejects panic, reset, trap and fake log fixtures and reports an image
  purpose mismatch as inconclusive. Keep these separate from ordinary guests.
- Run the [benchmark workflow](../../.github/workflows/bench.yml) on all
  three targets. Passing this workflow establishes that the workloads can
  execute and return. The layout figures do not establish a throughput gain.
- For the scope of the native x86 timing tests and the RV64 projection,
  fault and settlement exercises, see the [test guide](../../server/tests/README.md).
  A Linux counter observation, a host test and a QEMU guest answer different
  questions. Physical-board coverage remains open.
