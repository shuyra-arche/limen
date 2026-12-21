# Evidence and costs

[Method](README.md) · [Operation checks](operations.md) · [Test index](witnesses.md) · [Measured layouts](layouts.csv)

## First publication of a Recoverable Flat

[H76](../../server/tests/basis/hold/recoverable.rs#L495) checks proposed terms before publication.
The same 23 focused tests passed on [b6331102](https://github.com/shuyra-arche/limen/tree/b633110294a5f7673ed29a50db70cf92709ab41c)
with the new test and after omitting the constant zero lower bound.
See [the owner of each recovery decision](memory.md#why-recovery-keeps-separate-records).

Using the [RV64 release measurement](#storage-and-single-frames), one
`RecoveryPermit` went from 40 to 32 bytes and the ten-grant issuer
`Batch` from 416 to 336. Both builds emitted 2,226 stack frames.
Of 2,225 matched by name, three changed. `Flat::release_content` grew
from 912 to 928 bytes. `RecoveryRole::check` fell from 96 to 80 and
`Flat::check_recovery_reference_locked` from 224 to 208. The largest
individual frame remained 11,360 bytes in `Flat::merge`. These measurements
leave the configured capacities and stack budgets unchanged.

## Original requests and settlement

Compare [261f0184](https://github.com/shuyra-arche/limen/tree/261f0184b0511ac87c013317667cee35f40b813b)
and [91201d2b](https://github.com/shuyra-arche/limen/tree/91201d2b35fc80d6d23d0dad6d8e6c80062854b4).
Both already use the original requests for Zero and Copy. Follow
[the action table](../memory-maintenance.md#content-decisions) for the
admission rules and [the ownership walk](memory.md) for the joint commits.
The older comparisons below keep their own baselines.

### What a retry must preserve

The same named checks ran on both sides of each change. The five
selections overlap (66, 68, 78, 101 and 167 host tests respectively).
They cover 167 distinct cases.

- [Content history](../../server/tests/basis/hold/content.rs#L400).
  Closing can make a prepared Resume read as cancelled while its Slot
  still owes settlement. An acknowledgement for the replaced Resume
  leaves the new Discard and original publication intact.
- [Care takeover](../../server/tests/basis/hold/recoverable_integration.rs#L1116).
  Repeating consent and attempting takeover must preserve the original
  round. A [spent confirmation](../../server/tests/basis/hold/recoverable_integration.rs#L1004)
  cannot open the Cell a second time.
- [Placement](../../server/tests/basis/hold/instance_reuse.rs#L73).
  Refusal leaves the private Cell available. A successful retry needs
  no replacement input. A saved Release survives physical return.
- [Narrowing](../../server/tests/basis/mapping/lifecycle.rs#L161) can
  leave a target without a replacement Grip. [A reused native position](../../server/tests/basis/mapping/memo.rs#L292)
  cannot complete the original edit.
- [Cage reuse](../../server/tests/basis/cage/receive.rs#L694).
  Even equal local keys and an identical wire value cannot substitute
  for the original Cage and installation.

### Host and target checks

On `nightly-2026-11-25` the host workspace passed 721 tests, including
418 Server tests, with warnings denied.

```sh
RUSTFLAGS=-Dwarnings cargo test --locked --offline --workspace --no-fail-fast
```

All 418 Server cases also passed on the earlier production sources
with the updated tests. To repeat, use `server/tests` from the candidate
on the earlier checkout and run `cargo test --locked -p limen-server --lib`.
Two calls in [the material fixture](../../server/tests/basis/material/mod.rs)
require the earlier private API. The unadapted fixture reports `E0061`
and `E0599`. Use the three-argument `Hint::accept` and compare the single
audience returned by `check_prepared` on that checkout. Keep the assertion
that observing the prepared access leaves the Palm intact. The candidate
checks both audience members.

The two opt-in x86_64 TSC tests passed separately. The verification
workspace passed 40 tests. The all-targets host check, repository checks,
Treaty and Sync compiler contracts, Debug and Release builds of Server,
Client and Platform, and Boot contracts passed. The target builds and
Boot checks covered RV64, x86_64 UEFI and AArch64 UEFI.

RV64 public rustdoc JSON matched for 844 exported paths, 1,048 public
functions, 1,613 non-blanket implementations and 4,242 auto trait
implementations. Resolve re-exports before comparison. The two private
payloads behind existing aliases moved within `hold/data`. Normalize
`decision::Record` to `index::Record` and `evidence::ContentEvidenceBinding`
to `confirmation::ContentEvidenceBinding` only when the type itself has
no exported name. The Treaty sources did not change.

### Capacity and frame changes

`reserve_from_cage` still allows ten Turn positions. Seven cover the
holding path, two cover the issuing Unit and Cage, and one covers the
reservation. [The pin array](../../server/src/span.rs#L180) now reserves
four entries for the Pend depth. It previously used the nine source
Turn positions as its size. Neither static owner pins a Pend node.

The [RV64 Release procedure](#storage-and-single-frames) measured 152
to 136 bytes for `Admission<NestReserve>` and 176 to 160 for
`ReserveDelivery`. `Data` and `Grip` remain 24 bytes each. The decision
record and the confirmation binding remain 104 bytes each. The Flat
maintenance request payload (`Work`) remains 128 bytes, `Active` 88,
an access 136 and a View 440.

| RV64 Release frame, bytes | Before | After |
| --- | ---: | ---: |
| `Flat::hold_private` | 1,200 | 1,184 |
| `Flat::hold_shared` | 1,312 | 1,248 |
| `Flat::transfer` | 1,728 | 1,712 |
| `Flat::release` | 1,024 | 1,248 |
| `Flat::begin_maintenance_held` | 336 | 400 |
| `Editor::advance_view` | 2,496 | 2,512 |
| `Custody::reserve_span_authorized` | 800 | 624 |
| `Custody::reserve_from_cage` | 1,408 | 1,024 |

Of 2,167 single frames paired by unique demangled name, 34 changed and
seven grew. The largest increase was 224 bytes in `Flat::release`.
Both objects had nine frames of at least 4 KiB. `Flat::merge` remained
the largest at 11,360 bytes. These counts exclude the cost of callees.

### Paired memory guests

Build separate target directories for the revisions. Run `flat-conversion`,
`zero-native` and `execution-lifecycle` in both profiles on all three
architectures. Include `owned-root` and `view-withdrawal` on RV64,
`smmu-nest` on AArch64 and `nest-lifecycle` on x86_64. Keep the ordinary
guest settings. Compare the recorded platform apart from the guest
digest, the firmware inputs and the QEMU executable digest. All 26
pairs matched those inputs with QEMU 11.1.3. Each checkout built its own
runner from the same sources.

The first RV64 Debug `owned-root` runs failed at different points.
The earlier image (`f539aa3dc86e`) failed waiting for the shared secondary
command at `GrantsReturned`. The candidate (`954eec832868`) reported
`Execution(Timing)` on Fund resume after Tock. Each unchanged image
passed in isolation and again in the complete Debug selection. The
timeouts and assertions stayed unchanged. The cause remains open.

The completed selections reported explicit completion for every guest.
In each profile, all 208 `PASS` lines and 12 `zero-native` records matched
by value and count within each pair. Of 120 layout records per profile,
only three WaitSet sizes changed on each of the three targets. In bytes,
`WaitSet<1,1>` went from 3,936 to 3,920, `<2,2>` from 7,952 to 7,920 and
`<1,32>` from 117,272 to 116,760.

These are all changes among 18 stack readings per profile. The smallest
observed margin after the change was 4,392 bytes. The measurements
cover these emulated paths only.

| Guest stack touched, bytes | Before | After |
| --- | ---: | ---: |
| x86_64 Debug Nest dispatcher | 31,096 | 30,952 |
| AArch64 Release execution Major | 6,384 | 6,608 |
| AArch64 Release Zero | 5,536 | 5,520 |
| x86_64 Release execution Major | 7,176 | 6,872 |
| x86_64 Release execution dispatcher | 11,256 | 11,208 |
| x86_64 Release Flat split, 32 parts | 65,848 | 65,928 |
| x86_64 Release Flat merge, 32 parts | 100,248 | 100,328 |

## Native handoff checks

Compare [07031f48](https://github.com/shuyra-arche/limen/tree/07031f48936724d3c298811bb8e3f6df6479cf3c)
with [8bf2beb1](https://github.com/shuyra-arche/limen/tree/8bf2beb19eea3ec6771b9c04581c88a16ab09a27).
The [handoff](memory.md#map-and-project) uses the same Turn and pin
capacities as the coordinate split below. To reproduce the target
comparison, apply only the [four guest test changes](https://github.com/shuyra-arche/limen/commit/c587fa96ef334213f5b1790d8a403f5f63f5b9c5)
to the earlier revision. Use separate Cargo target directories.

### Failure and retry

- [Private cancellation](../../server/tests/basis/material/mod.rs#L429)
  can be pending beside the withdrawal of another View. Presenting
  the wrong Grip leaves both intact. Acceptance changes the owner
  without relocating the stored translation.
- [Successful device unmap](../../server/tests/basis/mapping/memo.rs#L367)
  leaves an occupied position with an empty leaf until the logical
  settlement succeeds. A second edit sees no leaf to unmap.
- [CPU refusal](../../server/tests/metal/memory/mmu/internal/mapping.rs#L309)
  leaves the same Palm and no Memo on two successive attempts.
  [Device refusal](../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L374)
  leaves the descriptor empty and the previous Memo with just one View.
  A [cancelled reservation](../../server/tests/metal/memory/mmu/external_context.rs#L224)
  cannot consume the sole device slot after reissue.
  [Fixed admission](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fixed.rs#L259)
  is active before the first poll.
- The [effect fixture](../../server/tests/custody/effect.rs) first compiles
  valid calls, then requires three aliasing errors (`E0499`) and three
  replay errors (`E0382`). Three invalid substitutions must fail with
  `E0599`. A CPU slot cannot publish a device leaf. A device slot cannot
  stage private CPU work. A two-slot store cannot report a single owner.
  The [public caller](../../server/tests/basis/relations.rs#L303)
  checks that the joint commit stays private, the Metal values cannot
  be copied or opened, and safe code cannot publish an entry.

### Builds and interface

On `nightly-2026-11-25`, the warnings-denied host workspace passed 717
tests. The two opt-in TSC tests passed separately. The verification
workspace passed 40 tests. Debug and Release builds, the maintenance
example, guest test and bench checks and the Boot compiler contracts
passed on all three targets. The public Boot fixture covers 30 individual
refusals and 56 groups with 182 expected diagnostics. The effect and
coordinate probes run separately.

The RV64 public rustdoc JSON comparison found the same 1,048 Server
function signatures and 618 re-exports. Metal adds two re-exports and
exposes the documentation of four existing methods. The same consumer
using type inference compiled on both revisions. Importing both page
types by name failed with `E0432` on the earlier revision and succeeded
on the new one. See [mapping callers](migration.md#mapping-callers).

### Native storage and frames

The [RV64 Release measurement](#storage-and-single-frames) reports the
same CPU storage for one and two positions (464 and 920 bytes), the same
single device position (104 bytes) and the same View (440 bytes).
The largest single frame remains 11,360 bytes in `Flat::merge`. Both
objects have nine frames of at least 4 KiB.

| Single frame in bytes | Before | After |
| --- | ---: | ---: |
| CPU `map_checked`, ordinary | 1,904 | 1,936 |
| CPU `map_checked`, resident | 2,080 | 2,112 |
| CPU `map_checked`, recovery | 2,640 | 2,656 |
| CPU `project_checked` | 2,912 | 2,848 |
| Fixed `map` | 1,440 | 1,456 |
| Device `map_reserved` | 624 | 608 |
| Device `project_audience` | 2,048 | 2,032 |
| `View::adopt`, CPU | 1,328 | 1,056 |
| `View::adopt`, fixed | 992 | 1,040 |
| `View::adopt`, device | 992 | 1,120 |

The compiler changed its inlining decisions. For example, the ordinary
CPU Turn frame went from 1,824 to 240 bytes and the new object contains
a separate 1,264-byte `CustodyPosition::map` frame. The single frames
alone cannot establish a whole-stack bound.

### Matched guest runs

Each revision completed 226 ordinary QEMU runs. Each profile had 30
x86_64, 28 AArch64 and 55 RV64 images. Every pair had the same machine
settings, firmware inputs and QEMU executable digest. Each guest reported
explicit completion. Comparing each image's serial output by content
and repetition count matched 1,116 `PASS` lines per revision. All 645
layout, pool and configuration records per profile matched without
renaming. The new revision also completed 12 Bench workloads. These
checks cover emulation and make no throughput or physical-board claim.

Use the [guest stack procedure](#guest-stack-observations) below with
the two revisions above. Both ran eight additional instrumented images.
The table lists the changed high-water marks in bytes across 54 ordinary
and 10 instrumented readings per revision. The x86_64 Nest dispatcher
appears in both sets. Its readings agreed in each profile, so the table
lists its change once. The largest increase was 192 bytes on the x86_64
deadline path, with 23,992 bytes untouched. The smallest observed margin
was 4,392 bytes on the AArch64 Debug execution lifecycle's main stack.
That reading was unchanged.

| Target | Guest stack | Budget | Before | After | Change | Untouched |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 Release | `execution-lifecycle-major` | 32,768 | 6,904 | 6,872 | -32 | 25,896 |
| x86_64 Release | `execution-lifecycle-dispatcher` | 65,536 | 11,464 | 11,208 | -256 | 54,328 |
| x86_64 Release | `nest-lifecycle-dispatcher` | 65,536 | 11,976 | 11,960 | -16 | 53,576 |
| x86_64 Release | `sign-deadline-unit-0` | 32,768 | 5,320 | 5,288 | -32 | 27,480 |
| x86_64 Release | `sign-deadline-unit-1` | 32,768 | 8,584 | 8,776 | +192 | 23,992 |
| x86_64 Release | `nest-lifecycle` | 131,072 | 29,928 | 29,272 | -656 | 101,800 |
| x86_64 Release | `boot-handoff` | 131,072 | 11,048 | 10,936 | -112 | 120,136 |
| AArch64 Release | `sign-deadline-unit-0` | 32,768 | 4,800 | 4,960 | +160 | 27,808 |
| AArch64 Release | `sign-deadline-unit-1` | 32,768 | 8,336 | 8,512 | +176 | 24,256 |
| AArch64 Release | `boot-handoff` | 131,072 | 29,808 | 28,928 | -880 | 102,144 |
| RV64 Debug | `owned-root` | 196,608 | 135,832 | 135,112 | -720 | 61,496 |
| RV64 Release | `delegated-cage-creator` | 32,768 | 5,384 | 5,352 | -32 | 27,416 |
| RV64 Release | `sign-deadline-unit-0` | 32,768 | 4,416 | 4,400 | -16 | 28,368 |
| RV64 Release | `sign-deadline-unit-1` | 32,768 | 8,144 | 8,016 | -128 | 24,752 |
| RV64 Release | `SBI sign-deadline-unit-0` | 32,768 | 4,416 | 4,400 | -16 | 28,368 |
| RV64 Release | `owned-root` | 196,608 | 38,528 | 37,744 | -784 | 158,864 |

## Lane checks

Run `cargo test --locked -p limen-server --lib lane::tests` for the interval
checks. [Scope reuse](../../server/tests/lane/mod.rs#L159) forces the same
slot and generation to name a new record. A live record blocks a scope
change. After removal and reissue, both reads and edits reject the old key.

The [Flat fixture](../../server/tests/basis/coordinates.rs) also attempts
to call the removed table accessor and read both storage fields. The
[contract check](../../server/tests/entry/boot/contracts.sh) requires
one missing method and two private fields in addition to the original
constructor checks.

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

- [Independent lanes](../../server/tests/lane/mod.rs#L126) allow an
  enclosed interval in another lane. Removal and reuse preserve the
  original enclosing key. One shared conflict index would give a different
  answer.
- A reused physical extent has a [new Cell identity](../../server/tests/basis/material/cell.rs#L23).
  A previous holder cannot reopen the [next admission](../../server/tests/basis/material/admission.rs).
  [Page selection](../../server/tests/basis/hold/flat.rs) checks byte bounds
  and key projection. The [Flat round trip](../../server/tests/basis/hold/instance_reuse.rs#L241)
  checks the original generation and start with a real Cell, two one-slot
  Flats and the original transfer receipts. [Address search](../../server/tests/basis/mapping/nest.rs)
  respects the guard and checked arithmetic at the last aligned address.
- A [delayed Zero cancellation](../../server/tests/basis/hold/shared.rs#L570)
  cannot withdraw its replacement. Mixing [Copy generations](../../server/tests/utils/allocator/source.rs#L3959)
  cannot accept either side. These two assertions also ran with the original
  receivers on the starting implementation.
- After [source withdrawal](../../server/tests/basis/mapping/pager/binding.rs#L148),
  the surviving reservation still refuses ordinary Map. A second Span
  takes the only source position. The old Span cannot use or detach
  that source. It can leave while the second Span remains bound.
  An ordinary reservation reissued at the same address accepts Map
  under its new identity. The test releases the actual Select holding.
- The [compiler fixture](../../server/tests/entry/boot/contracts.sh) builds
  each coordinate module without its peers or the Server library. Three
  sibling callers originally produced five privacy diagnostics. The external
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
[Map workspaces](../../server/src/custody/internal/view/mod.rs#L30)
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

- Run the [receiver reuse test](../../server/tests/basis/material/mod.rs#L802)
  with the original holding still live. Reusing the same Palm, byte range
  and source must invalidate the old Hint and cancel request.
- Run the [RV64 byte request](../../server/tests/metal/memory/mmu/riscv64/internal/owned/direct_bytes.rs#L176)
  in `owned-root`. A rejected write leaves the read preparation intact.
  Successful submission empties the Palm. A repeated submission or cancel
  cannot affect either the consumer or the next generation.
- Run `bash server/tests/entry/boot/contracts.sh "$target"` on each target
  below. At `55b304da` the fixture checked 49 groups with 166 expected diagnostics
  in addition to the 30 individual cases. The five new diagnostics guard the
  private Palm and ID fields, internal discovery and both ID substitutions.

The Debug `boot` guest printed 162 layout rows on RV64, 174 on x86_64 and
168 on AArch64. After pairing the six renamed rows for the request, receiver
and four pool capacities, every reported size and alignment matched its
baseline on the same target. A one-entry pool uses 104 bytes and the Palm
uses 88 bytes. In the RV64 Release compiler output, the Grip alone uses
24 bytes. Its audience remains with the owner. At that checkpoint the consumer access
occupied 136 bytes. See [physical access storage](#physical-access-storage) for the subsequent change.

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

The counts here belong to the Flat and Nest review at `0b4438b0`.
Use [native handoff checks](#native-handoff-checks) for the latest run.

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

## Physical access storage

Compare `ddaa448` with `bad5b2b`, which moved audience selections to View.
The measurements below predate the removal of device command handling.
Build each checkout in its own target directory with the pinned toolchain.

```sh
cargo rustc --locked -p limen-server --lib --release --target riscv64gc-unknown-none-elf -- \
  -Zprint-type-sizes -Zemit-stack-sizes --emit=obj
```

| RV64 Release, bytes | Before | After |
| --- | ---: | ---: |
| Physical Access | 136 | 56 |
| ByteRequest | 232 | 120 |
| DMA Command | 320 | 224 |
| View | 440 | 440 |
| Pending View protection | 152 | 152 |

The rows include nested values and cannot be summed. The two audiences
stay with their View revision. The CPU request and DMA command recover
exclusive terms from the original Cell. Both use the existing Turn and pins.

| RV64 static frame, bytes | Before | After |
| --- | ---: | ---: |
| `Hint::accept_for` | 624 | 688 |
| `ByteRequest::submit_prepared` | 1,056 | 1,008 |
| `ByteRequest::advance` | 1,168 | 1,040 |
| `dma::Command::submit` | 1,088 | 1,040 |
| `dma::Command::advance` | 464 | 464 |

Both objects have nine frames of at least 4 KiB and a largest frame of
11,360 bytes. These are individual static frames. Total stack use depends
on the call path, interrupts and stack switches.
