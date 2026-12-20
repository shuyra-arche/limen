# Evidence and costs

[Method](README.md) · [Operation checks](operations.md) · [Test index](witnesses.md) · [Measured layouts](layouts.csv)

## Coordinate and owner checks

Compare the [original Grip revision](https://github.com/shuyra-arche/limen/tree/55b304dacb30b5d9d3c284f6c0e4062010cf382d)
with the [tested implementation](https://github.com/shuyra-arche/limen/tree/e7d7c8fc48b692b7a48afad9ed57812c377a655b).
The two `server/src` trees are `78b1f810c48fe8404274e341083a10cb2143cf3d`
and `7e194bceedc80c87f7dff9e918b03f51f511ff93`. Use
`git rev-parse HEAD:server/src HEAD:server/tests/basis HEAD:verify` to
identify an equivalent build. The latter two trees at the tested revision
are `3485d7ce463505955d21a6ece093f29084cbd7e6` and
`4f4a7e4e7f352c8f45b4da9b0be8b75f6b9c9d17`.

### Counterexamples

- [Independent lanes](../../server/tests/utils/index.rs#L279) allow an
  enclosed interval in another lane. Removal and reuse preserve the
  original enclosing key. One shared conflict index would give a different
  answer.
- A reused physical extent has a [new Cell identity](../../server/tests/basis/material/cell.rs#L23).
  A previous holder cannot reopen the [next admission](../../server/tests/basis/material/admission.rs).
  [Logical selection](../../server/tests/basis/hold/flat.rs) checks both the
  local generation and start. [Address search](../../server/tests/basis/mapping/nest.rs)
  respects the guard and checked arithmetic at the last aligned address.
- A [delayed Zero cancellation](../../server/tests/basis/hold/shared.rs#L570)
  cannot withdraw its replacement. Mixing [Copy generations](../../server/tests/utils/allocator/source.rs#L3929)
  cannot accept either side. These two assertions also ran with the original
  receivers on the starting implementation.
- After [source withdrawal](../../server/tests/basis/mapping/pager/binding.rs#L120),
  the surviving reservation still refuses ordinary Map. Reissuing at the
  same address creates a distinct identity. Both revisions passed this
  behavior check.
- The [compiler fixture](../../server/tests/entry/boot/contracts.sh) builds
  each coordinate module without its peers or the Server library. Three
  sibling callers must fail with five specific privacy diagnostics. The external
  fixture checks 30 individual refusals and 52 groups with 173 expected
  diagnostics. These cover controller-free cancellation, acting with
  observation rights, bypassing the Deck commit and mutating a binding.

### Host and targets

With `nightly-2026-11-25` and warnings denied, the workspace passed 716
tests. Both opt-in Linux TSC checks also passed with the
[documented CPU affinities](../../server/tests/README.md#native-x86-linux-tsc-checks).
The verification workspace passed 40 runner tests. Clippy checked the
runner, observer and verification build tools with warnings denied. The
[build commands](../../README.md#build-and-test) and [test guide](../../server/tests/README.md)
describe the separate packages. Server, Client and the Metal platform built
in both profiles. The [maintenance example](migration.md#calling-maintenance)
compiled for all three targets.

### Native images

Use QEMU 11.1.3 and the [native runner](../../server/tests/README.md#native-guests).
Choose a fresh evidence directory and the matching package for each target
and profile. Run both profiles, adding `--release` for the second run.

```sh
config="target.$target.runner=['$runner','native','--evidence-root','$evidence']"
cargo -Z panic-abort-tests --config "$config" test --locked \
  --manifest-path verify/Cargo.toml -p kernel-guest -p "$package" \
  --target "$target" --tests --no-fail-fast
```

On the tested implementation, all 226 ordinary Test runs completed
explicitly on the first attempt. Each profile covered 30 x86_64, 28
AArch64 and 55 RV64 images. The initial matched sample contained 6, 5
and 9 respectively. Each comparison used identical QEMU
executable and firmware digests and machine settings. In RV64 `owned-root`,
ten selected serial checks agreed, including source withdrawal, fault
continuation, retry and independent View retirement.

In each profile the compared output contained 504 boot size and alignment
rows, 69 pool rows, 60 conversion sizes and 12 zero-native configuration
rows. All 645 matched after updating four receiver labels. Compare each
set independently. Several rows describe embedded positions.

The starting RV64 Release `owned-root` run missed the armed timer in
`fund_entry.rs`. An intermediate Debug run returned `Execution(Timing)`
in `rooted_fund.rs`. Each nine-image RV64 set passed when rerun on its own.
For both retries the nine image SHA-256 digests matched the first run.
The checks and deadlines were unchanged. These retries are separate
from the final candidate's results.

The separate [Bench build and selection](../../.github/workflows/bench.yml)
ran `clock`, `room-admission`, `sync` and `sync-local` on each target.
The runner verified all twelve completions and produced measurements and
summaries for each. These runs establish execution coverage. They provide
no comparison of throughput or physical-board behavior.

### Storage and single frames

The RV64 Release compiler still reports 232 bytes for `CellStorage`, 216
for its general storage, 416 for `NestStorage`, 80 for a Span and 64 for
a Memo. The 72-byte Pager occupies the old recovery directory's position.
The Grip book shrank from 56 to 40 bytes. Its dedicated 16-byte exception
now sits beside it, so the total allocation did not shrink. The
[placement query](../../server/src/basis/mapping/pager/bond.rs) borrows
the 72-byte recovery window. A caller that must cross a Turn copies it.

For the following single frames, use the repository toolchain and target
flags at each revision. Read the ELF object's `.stack_sizes` records.

```sh
cargo rustc --locked -p limen-server --lib --release \
  --target riscv64gc-unknown-none-elf -- \
  -Zprint-type-sizes -Zemit-stack-sizes --emit=asm,obj
```

| RV64 Release frame | Original Grip revision, bytes | With owner split, bytes |
| --- | ---: | ---: |
| `Editor::map_checked` ordinary | 2,096 | 1,904 |
| Same ordinary call's `TurnPlan::acquire` | 1,664 | 1,824 |
| `Editor::map_checked` resident | 2,288 | 2,080 |
| `Editor::map_checked` recovery | 2,816 | 2,640 |
| `Editor::project_checked` | 2,912 | 2,912 |
| `State::has_recoverable_contents` | 32 | 32 |
| `settle_zero` / `settle_copy` | 512 / 752 | 512 / 752 |
| `settle_observed` for Zero / Copy | 624 / 1,104 | 640 / 1,104 |
| `grip::Access::check_pair` | 80 | 112 |
| Largest frame, `Flat::merge` | 11,360 | 11,360 |

Each object contains nine frames of at least 4 KiB. A single frame
excludes descendants, interrupts and stack switches. The
[Map workspaces](../../server/src/custody/internal/view/mod.rs#L37)
keep their original bounds of 17 Turn positions and 8 pins for ordinary
admission, 26 and 10 for resident, 39 and 18 for recovery. Those are
prepaid capacities. Actual participation depends on the grants and shared
owners for that request.

### Guest stack observations

The ordinary `flat-conversion` and `zero-native` images report their own
stack usage. Repeat RV64 `owned-root`, x86_64 `nest-lifecycle` and both
UEFI `boot-handoff` images in each profile with [stack painting](../../server/benches/custody/README.md)
enabled by `LIMEN_MEMORY_MEASUREMENT=1`. Each row below gives touched bytes
in one completed invocation. Arrows go from the original Grip revision
to the owner split. A single value was the same on both. Painting excludes
live frames and a guard. The observed headroom covers only these executions.

| Target | Scenario | Budget | Debug | Release |
| --- | --- | ---: | ---: | ---: |
| x86_64 | `boot-handoff` | 131,072 | 42,448 → 42,480 | 10,856 → 11,032 |
| x86_64 | `flat-merge-32` | 2,097,152 | 363,160 | 100,296 |
| x86_64 | `flat-split-32` | 2,097,152 | 203,400 | 65,896 |
| x86_64 | `nest-lifecycle` | 131,072 | 93,352 → 93,368 | 28,856 → 29,912 |
| x86_64 | `nest-lifecycle-dispatcher` | 65,536 | 31,096 | 11,960 |
| x86_64 | `zero-native` | 32,768 | 26,504 | 6,050 |
| AArch64 | `boot-handoff` | 131,072 | 106,624 → 106,736 | 28,480 → 29,808 |
| AArch64 | `flat-merge-32` | 2,097,152 | 364,696 | 99,024 → 98,992 |
| AArch64 | `flat-split-32` | 2,097,152 | 204,648 | 65,616 → 65,584 |
| AArch64 | `zero-native` | 32,768 | 26,976 | 5,520 |
| RV64 | `flat-merge-32` | 2,097,152 | 364,104 | 99,736 → 99,800 |
| RV64 | `flat-split-32` | 2,097,152 | 203,968 | 65,336 → 65,400 |
| RV64 | `owned-root` | 196,608 | 136,040 → 135,832 | 35,840 → 38,640 |
| RV64 | `zero-native` | 32,768 | 26,288 | 5,392 → 5,552 |

Among these observations the largest increase was 2,800 bytes for the
optimized RV64 `owned-root` run. It left 157,968 untouched. The optimized
AArch64 `boot-handoff` and x86_64 `nest-lifecycle` runs touched another
1,328 and 1,056 bytes and left 101,264 and 101,160 respectively. Running
the instrumented Release images again, this time testing the candidate
first, reproduced each reading.

The original instrumented RV64 Debug image first failed a timer-progress
assertion in `user_timer.rs`, then returned `Execution(Timing)` from
`rooted_fund.rs`. Neither run yielded a watermark. Three further pairs
used the same image digests, firmware, QEMU settings and deadlines.
All six runs completed with the Debug values shown above. The initial
candidate run also completed. Treat the two original failures as timing
observations, without inferring a change in timer reliability.

## Cell access checks

The following results describe [55b304da](https://github.com/shuyra-arche/limen/tree/55b304dacb30b5d9d3c284f6c0e4062010cf382d).
The [Grip migration](migration.md#physical-access-via-grip) starts
at [`0b4438b0`](https://github.com/shuyra-arche/limen/tree/0b4438b092db0643aa754fa46833f183c6f92177).
The storage and stack comparisons in the later sections cover the earlier
Flat and Nest review. Keep its CSV and test counts with that revision.

- Run the [receiver reuse test](../../server/tests/basis/material/mod.rs#L745)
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

The historical CSV names are relative to `limen_server::basis` except `internal`, which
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
