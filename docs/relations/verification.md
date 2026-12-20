# Evidence and costs

[Method](README.md) · [Operation checks](operations.md) · [Test index](witnesses.md) · [Measured layouts](layouts.csv)

## Cell access checks

The [Grip migration](migration.md#move-physical-access-names-into-cellgrip) starts
at [`0b4438b0`](https://github.com/shuyra-arche/limen/tree/0b4438b092db0643aa754fa46833f183c6f92177).
The storage and stack comparisons in the later sections cover the earlier
Flat and Nest review. Keep its CSV and test counts with that revision.

- Run the [receiver reuse test](../../server/tests/basis/cell/mod.rs#L744)
  with the original holding still live. Reusing the same Palm, byte range
  and source must invalidate the old Hint and cancel request.
- Run the [RV64 byte request](../../server/tests/metal/memory/mmu/riscv64/internal/owned/direct_bytes.rs#L176)
  in `owned-root`. A rejected write leaves the read preparation intact.
  Successful submission empties the Palm. A repeated submission or cancel
  cannot affect either the consumer or the next generation.
- Run `bash server/tests/entry/boot/contracts.sh "$target"` on each target
  below. The fixture now checks 49 grouped cases with 166 expected diagnostics
  in addition to the 30 individual cases. The five new diagnostics guard the
  private Palm and ID fields, internal discovery and both ID substitutions.

The Debug `boot` guest printed 162 layout rows on RV64, 174 on x86_64 and
168 on AArch64. After pairing the six renamed rows for the request, receiver
and four pool capacities, every reported size and alignment matched its
baseline on the same target. A one-entry pool uses 104 bytes and the Palm
uses 88 bytes. In the RV64 Release compiler output, the Grip alone uses
24 bytes. Its audience remains with the owner. The whole consumer access
still occupies 136 bytes.

Using the Release object method below, the largest RV64 static frame
remained 11,360 bytes and nine frames reached 4,096 bytes on each side.
Individual Care paths changed as follows.

| Static frame | Before, bytes | With Grip, bytes |
| --- | ---: | ---: |
| Zero `cancel_prepared` | 304 | 112 |
| Copy `cancel_prepared` | 496 | 176 |
| Zero `finish_accepted` | 432 | 464 |
| Copy `finish_accepted` | 1,168 | 1,216 |

These measurements cover static frames and supplied storage. They do not
measure complete call stacks, execution time or hardware headroom.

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
2,216 after the change. The largest falls from 12,080 to 11,360 bytes.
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
  public boundary and host owner tests. The reviewed source passed 445
  tests here. The broader workspace run includes these cases. Do not add the
  two totals.
- Run `bash server/tests/entry/boot/contracts.sh` with each target from
  the layout list. In addition to the accepted fixture and the 30 single-case
  rejection cases, the [relationship contracts](../../server/tests/basis/relations.rs)
  check 46 groups with 161 expected diagnostics per target. These checks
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
