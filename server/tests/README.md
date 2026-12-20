# Limen tests

The workspace defaults to the native Host target. Ordinary contracts use Rust's
native harness. Owner-local assertions live under `tests/entry`, `tests/basis`,
`tests/units` and `tests/metal`. Private unit tests are declared by the production owner;
public Metal Host contracts are discovered automatically through the standard
`server/tests/metal/main.rs` integration root of `limen-server`. The Rust
library crate uses the default Cargo-derived name `limen_server`. The public
Basis suite in `server/tests/basis/main.rs` links the ordinary library and checks
the processor protection required to observe a fault slot. No artificial
Host Bench root is needed: the existing measurements use verification images,
and ordinary Cargo test and bench discovery remains enabled.

Native images in the verification workspace link the same kernel modules through
the `guest-kernel` crate root. That root includes the private owner fixtures for
installation, delivery and retirement contention. The ordinary `limen-server`
crate omits those fixtures on every target.

The RV64 `owned-root` image supplies the mapped User pages, assembly entry
points and controller fixtures. The call sequences and expected results live
under `tests/units/routed`. They run in that same image so admission, delivery
and return are exercised against the original mappings. Host tests under
`tests/units/request.rs` check the retained record independently of those pages.
The Host fixture in `tests/units/delivery.rs` races Grant against cancellation,
role revocation and exit of the original receiver binding. Each competing
operation also runs in a fixed order before and after Grant. The tests check
the winning state, independent reads, retained holdings and edge capacity
after retirement.

In the four-hart RV64 `owned-root` guest, two fixed-local Users on separate
Decks exercise Bytes, Payload, Share, Transfer, narrowed Derive and Initial
Open. The receiver uses its live View. The sender uses its own installed
root with disjoint, fixed input and output pages. Both return through the
original hart. The two local Copy tests remain as controls.

For each operation the resident dispatchers race the pending call against
Cancel, Deliver revocation and the receiver's last departure through End.
Each pair also runs both fixed orders on fresh records. These 54 trials
check both User results against the queue head, source and destination
holdings, paired products or child, and final settlement. A rejected
Cancel cannot make a delivery stale. A successful Open publishes the
original Route and its Receipt without creating a delivery history.

Run from the repository root to select the pinned toolchain.

```sh
RUSTFLAGS=-Dwarnings cargo test --locked --workspace
cargo test --locked --manifest-path verify/Cargo.toml --target x86_64-unknown-linux-gnu
```

Private owner unit tests use the controlled Host processor and Sync fixture
selected by `cfg(test)`. This lets them exercise the real protected state and
joint operations without claiming native execution. In contrast, public Host
integration tests link the ordinary library, which has no installed local
processor protection: `LeafLock` and `TurnLock` must reject acquisition with
`Context`. Compiling Basis and Cross APIs for Host does not grant that authority.

The [coordinate fixture](basis/coordinates.rs) compiles Cell, Flat and Nest
independently on each target. Each invocation omits the other coordinates,
the Server library, grants, native custody and Turn. A second compilation
checks the exact diagnostics for constructing identities or layouts outside
the issuer. The owner tests in
`basis/material`, `basis/hold` and `basis/mapping` exercise stale preflights, replacement and
generation exhaustion, reader retention, original refunds and both orders of
Seat rollback and departure. The interval tests compare all 441 pairs from
seven endpoints. The list tests compare all 65,536 length-eight sequences
over four keys with a reference FIFO. The RV64 `owned-root` guest tests the
original recovery input, two Decks on one Memo, Protect, retained history
after removal and rejection of the wrong Deck or revision. The portable
`flat-conversion` guest records the Split and Merge stack marks at 32 parts.

Run `bash server/tests/entry/boot/contracts.sh` for the external compiler
contracts. The fixture includes `tests/basis/relations.rs`. It constructs the
typed supplies and checks that ticket swaps, private issuance and storage
access, mismatched supplies, rewriting the Nest of a fault notice, table initialization, grant
access through a DELETE recipient and ordinary republication of a returned
Recoverable Flat are refused. The fixture also rejects a missing maintenance
controller, observer or physical grants used as acting logical grants, direct
Deck commits and writes to a recovery binding. Each grouped check requires
the exact error code and count.

The same command builds the [native effect fixture](custody/effect.rs)
against the real slot operations. It checks that a second writer cannot
borrow the position, that a consumed handoff cannot be replayed and that
CPU and idle device slots expose different operations. The [external
caller](basis/relations.rs#L303) can name both Metal page types. It cannot
read their fields, copy a checked entry or publish it from safe code.

The Sign grant capacity and stale-generation contract uses the same scenario
body in the Host owner tests and the native `sign-tick-grants` guest. The Host
run checks publication, rollback and exact grant reclamation with its controlled
Sync fixture; the guest runs those assertions with actual dispatcher protection
and retains the native wait and Leave checks in the same image.

Use Cargo's module-path filters for Host contracts:

```sh
cargo test --locked -p limen-server --test metal -- platform::description::acpi
cargo test --locked -p limen-server --test metal -- platform::description::devicetree
```

The Identity compiler fixture and independent Module ELF Host package retain
their own compilation boundaries. They are not QEMU scenarios.

The verification workspace at `verify/` explicitly includes the Host
runner, machine observers, Guest support and the final image packages under
`verify/image/`. It shares one lockfile; its default member is only the Host
runner. Select the actual Package and target explicitly for guest or observer
execution. The production workspace retains its ordinary Host semantics.

## IDE project discovery

Open the repository root to load both Cargo workspaces. The checked-in
VS Code settings link both manifests and include the files that
rust-analyzer would otherwise exclude when `limen-server` and `limen-treaty`
also appear as dependencies of the verification workspace. Other
rust-analyzer clients can use the same `linkedProjects` and
`vfs.extraIncludes` entries with absolute paths. Cargo continues to discover
the Test and Bench targets, and the unlinked-file diagnostic stays enabled.

Host is the default analysis target. To inspect architecture-specific
code, install the corresponding Rust target and select it using the
editor's `rust-analyzer.cargo.target` setting (for example
`riscv64gc-unknown-none-elf`, `aarch64-unknown-uefi` or
`x86_64-unknown-uefi`), then reload the workspace. This is a local IDE
selection, not a Cargo default or an admission to build all Packages for
that target. The selected target controls actual conditional modules:
an inactive ISA, Host-only contracts, or native fixtures compiled directly
by rustc may not belong to the active crate graph. A single target cannot
make all mutually exclusive architecture/Host paths active at once.
Keep the unlinked-file diagnostic enabled to detect genuine orphan files.
For actual checks use the Package/target commands below rather than
compiling the whole verification workspace for one hardware target.

The Host analysis target can report a build-script warning for the
verification image packages. Their linker scripts require image metadata
from an admitted bare-metal or UEFI build of `limen-server`. A bare-metal RV64
analysis can also report a warning for the UEFI fixture's PE/COFF check.
Cargo still discovers the Test and Bench roots. Use the Package and target
commands below to build the intended images.

## Native guests

The verification workspace preserves three genuine guest build
boundaries: portable guest code (`kernel-guest`), guest code that requires
one specific ISA (`riscv64-guest`, `aarch64-guest`, `x86_64-guest`), and
independently built ELF images (`module-guest`). Each image Package expresses
its real compilation boundary, not its execution purpose. Cargo discovers
Test targets in `tests/` and Bench targets in `benches/` under the selected
image Package. Adding either kind to an existing Package needs no manifest
entry or CI change. Server owner implementations remain in `server/tests/`
and `server/benches/`; independent Metal/Backend composition fixtures stay
under the image owner's `tests/` directory.

The `guest-support` library supplies the machine declaration, standard
startup, compiler-collected harness, panic handler and completion transport.
Standard guest roots use `#![test_runner(harness)]` and
`#![reexport_test_harness_main = "collected"]`. The entry macro supplies the
harness and completion path according to the declared behavior:
`test: collected,` for independent `#[test_case]` functions,
`test: <Boot callback>,` for a stateful scenario, and
`bench: <Boot callback>,` for measurement. Scenario images reject
nonempty collections; collected suites reject empty collections.
The shared entry invokes the compiler-generated `collected` exactly
once, then invokes the selected callback if one is provided. Returning
normally completes the guest; a terminal callback retains its explicit
completion responsibility. A custom loader must enforce the same collection
and completion contract. Each image chooses its platform and optional
firmware preparation:

```rust
guest::entry! {
    platform: platform::Platform {
        interrupt: platform::Interrupt::Aplic,
        aclint: true,
        sstc: platform::Setting::Off,
        ..platform::Platform::native(1)
    },
    test: scenario::check,
}
```

Use a separate image when initial machine state, hardware topology or an
unretired resource requires isolation. Keep ordered preconditions, mutations
and assertions together in the scenario; do not turn dependent steps into
collected cases. Cases within a collected suite must be order-independent and
restore the state they change. The shared Boot, migration and synchronization
images compile their real backend with Rust's target configuration. Special
loaders can use the library's declaration and completion without adopting its
standard entry.
The strict-NX Module retention case owns such a loader. The completion
transport fixture explicitly uses `test: collected => check,` because it
verifies both compiler collection and terminal behavior. Owner-local
assertions remain in Entry, Basis and Metal. One explicit path to an
owner's test implementation is preferable to a registry of scenarios.

Shared behavior is not automatically execution infrastructure. Boot's
foundation contract and RAM/Pool preparation live under `entry/boot/`;
the latter supplies both Boot and Basis lifecycle scenarios. The migration
contract and its SBI/UEFI admission adapters live together under
`basis/execution/migration/`. Native clock observations and interrupt
consumer contracts belong to Chrono and Interrupt respectively.
The common MMU installation and binding contracts live under
`metal/src/memory/mmu/`. Each backend tests native descriptor rules and
controller admission under its own `tests/` directory. Temporary riscv64 and
x86_64 reception windows belong to their interrupt scenarios. The Boot handoff
test owns the pre-admission synchronization rejection check rather than
running it in every UEFI image.
The image packages under `verify/image/` hold their Cargo-discovered entries,
independent provider composition fixtures, shared machine declarations and
native image build boundaries. `verify/guest/` owns the reusable entry, machine declaration,
completion and PCI fixtures; its UEFI library supplies loader and board
services. Ordinary image Packages use the same build entry at
`verify/build/image.rs`; the independent Module Package uses its own build
entry. Both consume the direct Kernel dependency's published image and
handoff metadata through the Host `verification-build` library.
The real guest ELF extension is in `verify/image/elf/`, separate from the
Kernel linker layout. Only the independent Module package builds extra ELFs.

The UEFI address witness exercises both the early root and its owned
successor. It temporarily uses the original low ordinary stack and
exception entry to perform the native replacement; the original high stack,
image, and vector are checked again under the final root. The x86 fixture
borrows one exact original lower branch and only reserves ordinary space in
a different lower slot. The AArch64 fixture owns the replacement TTBR1 and
retains the independent early TTBR0; it does not grant private lower address
authority through the upper Deck.

The linked `.testenv` record describes the selected execution purpose
independently of the machine configuration (firmware, interrupt controller,
processor count, serial topology, IOMMU and PCI devices). The Runner rejects a
missing, malformed or unsupported declaration, including a mismatch between
the requested purpose and the compiled callback, before starting QEMU. The kernel still discovers real hardware
through the original firmware inputs. Debug and Release use the same rules.

Install the exact QEMU version from [qemu.version](../../verify/qemu.version), the required
firmware, and the selected Rust guest target. Only `module-guest` needs the
additional bare target for its independent AArch64 or x86_64 ELF images;
ordinary UEFI guests can compile without it.

```sh
rustup target add riscv64gc-unknown-none-elf aarch64-unknown-uefi x86_64-unknown-uefi
# Only for Module guests on the corresponding UEFI architecture:
rustup target add aarch64-unknown-none x86_64-unknown-none
CARGO_PROFILE_DEV_PANIC=unwind cargo build --locked --manifest-path verify/Cargo.toml \
    -p kernel-verification --target x86_64-unknown-linux-gnu
runner="$PWD/verify/target/x86_64-unknown-linux-gnu/debug/verify"
```

Run a single test with native Cargo selection and a fresh evidence root:

```sh
target=riscv64gc-unknown-none-elf
config="target.$target.runner=['$runner','native','--evidence-root','/tmp/limen-guest']"
cargo -Z panic-abort-tests --config "$config" test --locked \
    --manifest-path verify/Cargo.toml -p riscv64-guest \
    --target "$target" --test aplic
```

Compare each RV64 provider with the original on the same native consumer.
Use the runner and target above with a fresh evidence directory.

```sh
config="target.$target.runner=['$runner','native','--evidence-root','/tmp/limen-providers']"
cargo -Z panic-abort-tests --config "$config" test --locked \
    --manifest-path verify/Cargo.toml -p riscv64-guest --target "$target" \
    --test peer-unit-switch --test translation-provider \
    --test plic-sstc --test interrupt-provider --test sstc-provider
```

The translation variant delegates to the native provider, checks SATP
after each write and observes readback, tree and fetch maintenance. Both
images exercise the same peer switch and return their original supplies.
The interrupt variant substitutes supervisor reception registers and checks external
line enable and disable on the original hart. Both images use the same
PLIC receiver, complete the UART and RTC claims with the original source
and context, and reject stale evidence. The second UART completion must
reject both observation and actual platform acceptance from the prior round
without losing the current claim. The Sstc variant selects the direct
comparator independently at `Timer::admit_sstc::<R>`. Two providers use the
same non-generic Timer in sequence after the original line becomes idle.
Before either provider is used, another real CPU's description must be
rejected without a comparator access. An independently admitted SBI TIME
owner then clears and returns the same line without calling either Sstc provider.
Each provider also rejects a deadline issued by a second Clock on the same
hart and timebase. Arm, advance and rearm must leave the original comparison
and access counts unchanged on rejection. The tests check register accesses
at admission, arm, coverage, advance and clear, and retain the ordinary
two-IRQ consumer. Read counts must advance at each required observation.
Each admitted write occurs once.
All observations use the real CSR values. `sign-sbi-deadline` separately runs
the existing SBI TIME path with Sstc disabled. These cases do not substitute
the physical controller or prove the other targets or non-coherent RAM.

The three `chrono-provider` images consume the public Metal/Backend counter
contracts with two independently selected native delegates. The shared witness
under `verify/image/tests/chrono/` records each delegate's actual returned
count and frequency without changing either. Server supplies only the boot
fixture for this composition.

| Package / target | Native contract |
| --- | --- |
| `riscv64-guest` / `riscv64gc-unknown-none-elf` | Original DT timebase rate; `CounterRead` selection through `Counter::admit`; two live Clocks retain their own native reads and reject each other's Sample/Deadline domain |
| `aarch64-guest` / `aarch64-unknown-uefi` | Original timer description; `CounterFrequency` supplies actual CNTFRQ at admission and `CounterRead` supplies actual CNTVCT to each selected Clock |
| `x86_64-guest` / `x86_64-unknown-uefi` | Original q35/TCG CPUID lacks invariant-TSC qualification; both native TSC delegates are rejected with `VariableRate` before any provider read |

RV64 and AArch64 each request admission for another enabled CPU from the
original DT and require rejection before any provider access. Both then
admit on the actual major, sample the first Clock before and after admitting
the second, and interleave observations while both remain live. Every sample
must equal the selected delegate's recorded native count; the other delegate
and the admitted frequencies remain untouched. The other CPU is a rejected
scope, not a second executor. These observations do not establish a timing
bound or frequency stability. Positive invariant-TSC provider dispatch still
requires an environment that genuinely enumerates the necessary facts.

Select the Package and target from that table, using the runner prepared above
and a fresh evidence directory for each architecture/profile:

```sh
target=riscv64gc-unknown-none-elf
package=riscv64-guest
evidence=$(mktemp -d)
config="target.$target.runner=['$runner','native','--evidence-root','$evidence']"
cargo -Z panic-abort-tests --config "$config" test --locked \
    --manifest-path verify/Cargo.toml -p "$package" --target "$target" \
    --test chrono-provider
```

Guest selection is at the image boundary (`-p`, `--test`, `--tests`). Unlike
Host libtest, the bare-metal harness does not implement name filters for
individual cases; selecting an image runs its entire contract. Do not pass
libtest case filters after `--` to the native runner.

Add `--release` for the optimized image and select a fresh evidence root.
For independent Module images select `-p module-guest --test lifecycle`.
For all ordinary guests, select
`-p kernel-guest -p riscv64-guest --tests`
(or the actual ISA-specific package). Target CI uses `--tests` for the
selected execution packages. Check verifies package coverage with Cargo
metadata. The guest dependency check resolves each target separately and
requires its native Metal backend. The common boot image reports the shared
layout and its own backend's table types. Host model tests continue to cover
all backends. Each architecture/profile
job builds the runner once. Host observers, ordinary guests and Module
guests run as separate required steps with Cargo's `--no-fail-fast`.
A failing stage does not suppress another stage whose prerequisites are
available; any required failure still fails the job. A Cargo build failure
can prevent execution of targets in that invocation. On UEFI, only Module
requires the additional bare target, installed after the ordinary guest step.
The artifact retains per-stage Cargo logs and Actions step outcomes under
`.integration/stages/` (not a substitute for individual guest verdicts),
ordinary guest evidence under `.integration/guests/`, Module evidence under
`.integration/module/`, and the observer-owned records. A skipped or
cancelled stage is not evidence of a pass.
Ordinary completion requires QEMU exit 97 and successful process settlement.
The Runner records process facts separately from the native verdict. Guest
panic, ordinary shutdown, reset and trap are failures; deadline expiry is a
timeout, and incomplete execution or retirement evidence is inconclusive.
Serial output is diagnostic, never a generic success oracle.

The Runner uses the default OpenSBI, OVMF and AAVMF locations or the
`QEMU_OPENSBI`, `OVMF_DIR` and `AAVMF_DIR` overrides. The strict-NX Module
images explicitly choose the corresponding firmware variant. No fallback is
allowed if that firmware is absent. Only run trusted test images: native
semihosting is enabled to report completion.

## Processor startup acceptance

Run the Host contracts above and the following images in Debug and Release.
The [independent Processor images](../../verify/processor/README.md) exercise
their own entries. Only the full Server handoff images check the Boot stack
against the permanent Dispatcher selected for each participating processor.

| Contract | Evidence |
| --- | --- |
| Arrival and wake outcome | Host `entry/boot/arrival.rs` races two entries against an unknown wake. Exactly one enters. A required arrival waits for residency while an optional one may proceed. RV64 `execution-participation` exercises retry after refusal. x86_64 `apic-failure` distinguishes refusal before send from an unconfirmed INIT that retains the original page. |
| Late Server entry | RV64 `kernel-four-handoff` starts the last optional hart through SBI and waits for local Ready. The fixture reports `Unknown` to Server and holds that hart outside Server until the Major seals the Room and retires the old tables. The hart then uses the original argument, mapped stack and root to join the other processors. The two required peers still enter before Seal. |
| Boot to Armed | RV64 `kernel-single-handoff`, `kernel-dispatcher-handoff`, `kernel-four-handoff` and both UEFI `production-seal` images record the original 128 KiB Boot stack. The shared word is zero before wake and holds the original top after transfer and rejection of a repeated Seal. Each idle processor checks that top and its own 64 KiB Dispatcher slot. |
| Emergency before handoff | RV64 `runtime-panic-ownership` keeps the default 32 KiB initial stack and a 32 KiB peer stack. Both harts install independent Runtimes. Duplicate Panic supply must fail. The image has no resident Dispatcher stack or Secondary observation pointers. |
| Secondary after handoff | RV64 `runtime-secondary` supplies a 128 KiB Boot stack, one 64 KiB Dispatcher stack per hart and one independent 16 KiB Panic stack per slot. The peer launches directly on its Dispatcher stack. The Major arms Boot once after switching to slot zero and verifies rejection of a second arm. |

In `runtime-secondary` the Major supplies slot one from the original
`LaunchRecord` with `supply_minor`, prepares both slots and binds the set
before SBI wake. The peer checks its live SP, installs its Runtime and enters
the same set through `DispatchSet::run`. Only the resident entry acknowledges
the peer after checking its processor, its original stack range and a
software interrupt round trip. Both harts retain Bare addressing. The Server
handoff images above cover mapped entry and Room attachment.

The execution images also use `supply_minor` for each peer that enters a
Dispatcher. This covers one peer in `execution-migration` on all three targets
and two peers each in RV64 `execution-participation` and `fund-smp`. Before
`run`, each peer checks that it is on its original 64 KiB stack and has no
bound Dispatcher. The resident entry checks the expected processor and the
same stack range with the live SP inside it. The fourth participation hart
keeps a separate 32 KiB stack to exercise `DispatchError::Capacity`. The
limited Fund peer reaches its Dispatcher before testing the two-node limit.

On RV64, `root-round-trip`, `view-withdrawal`, `peer-unit-switch` and
`translation-provider` launch the peer on its 64 KiB Dispatcher stack.
The Major supplies slot one from the original launch record before SBI
wake. The peer checks its unbound launch state before `run` and verifies
its processor and original stack range before Room attachment.

The full `owned-root` workload exceeds 64 KiB in Debug. Its peer keeps a
32 KiB startup stack and takes the first independent 128 KiB Dispatcher
stack. In `high-peer-unit-switch` and `paired-unit-migration`, the peers
install the required root before entering their high Dispatcher stacks.

In `owned-root`, the third and fourth harts start after the published User
interrupt checks. The third reads the original shared word before the
second hart can change it. After withdrawal both harts confirm Bare at
context installation and retirement. The fourth confirms Bare again after
reassignment. Each rendezvous keeps its own ten-second deadline.

The rooted Kernel Fund test reserves wall time for six occupancies and
the 250 ms Tock wait. Each occupancy has a 260 ms ceiling. The 800 ms
charged quota applies across the entire period. The comparison reserves
160 ms of each ceiling for the stop, including restoration of the kernel
root when the timer becomes pending on the target. The guest observes the
earlier budget comparison through expiry and receives that interrupt while
the original wait is still pending. It requires a separate exact Tock
comparison and interrupt. After Tock, the final entry must still satisfy
the 20 ms Start and full stop margins. The guest
checks zero excess at every settlement and again when the period closes.
The separate User Fund retains its own 120 ms stop margin.

For each two-hart panic image, `machine-observer --test runtime-terminal` checks
the linked stack sizes, alignment and disjoint ranges. It runs the same ELF
first to ordinary completion and then with `limen.<image>=race`. Inside the
software interrupt each hart announces its capture and waits for its peer.
Each then checks that its own scratch register is still busy and acknowledges
the rendezvous. Both acknowledgements are required before either fault.
The timer bounds the waits. The trace must show both linked fault PCs,
exactly one hart reaching the selected capture after its own fault, and
the other reaching the linked wait instruction after its fault. Only the Secondary
case reports a diagnostic SP inside the original Boot stack. Both require
guest-originated shutdown and settled processes.

Inspect `observation.json` under `.integration/runtime-panic-ownership/<profile>/`
and `.integration/runtime-secondary/<profile>/` for the image digest, stack
ranges and hart outcomes. The four-hart case withholds an actual SBI success
at the Server boundary. It does not establish physical wake timing. Panic
contention here covers RV64 only.

## Hardware and resource contracts

| Owner | Native test entry / contract |
| --- | --- |
| Boot | `kernel-guest:boot-handoff`: original SBI/UEFI handoff, major/minor stacks, firmware reservation, memory admission and Foundation |
| Major address handoff | `riscv64-guest:address-handoff`, `x86_64-guest:address-handoff`, `aarch64-guest:address-handoff`: actual high PC, stack and exception entry, and one admitted firmware value through a new read-only address |
| Owned Kernel Nest handoff | `riscv64-guest:kernel-nest-handoff`, `x86_64-guest:address-handoff`, `aarch64-guest:address-handoff`: checked boot RAM → Allocator / Allowance → dedicated CellPage → owned native table → confirmed Major replacement → published Nest and Deck; the original boot material is retained |
| Dispatcher after owned root | RV64 `kernel-single-handoff`, `kernel-dispatcher-handoff` and `kernel-four-handoff` transfer to resident Dispatcher stacks and exercise Seal, ordinary K and first User dispatch. See [Processor startup acceptance](#processor-startup-acceptance) for the corresponding UEFI checks. |
| RV64 startup delivery | `kernel-delivery-handoff` and `kernel-copy-handoff` use the first User and an additional service in two separate boots. The former checks the exact input and output bounds, Reserve, pending Inspect and exit without business Forget. The latter reverses the two grants, then uses them correctly without a reservation. It checks both rejections and the original nonempty queue head. The dispatcher retires the first Cage. The fixture checks that retirement before returning the Route, peer and issuer materials. |
| RV64 paired startup | `kernel-paired-delivery` runs two Users on one hart with separate private roots, Cages, Start blocks, stacks and outputs. Cage reserves a Bytes result. Copy pulls the original queue head. Both inspect their own result after transport Forget and exit without business Forget. The dispatcher advances both Cages and the Loader. The fixture then checks the empty queue, returns the three Route and Receipt pairs and reclaims the role and queue roots. |
| Arm owned Lower handoff | `aarch64-guest:kernel-lower-handoff`: adopts an independently owned TTBR0 with the formal TTBR1 still live, rejecting a different predecessor or high switch path and confirming the exact prior pair on withdrawal. A second allocator-owned Lower cannot reuse that boot qualification; the installed pair stays unchanged and the never-installed target refunds its original page |
| AArch64 owned-Lower round trip | `aarch64-guest:kernel-lower-handoff` continues on the same high stack with two allocator-owned Lower trees, retaining the fixed Upper and the exact inherited low branch. Actual TTBR0 and different data at one VA distinguish K → T → K, with the original stack frame and restored vector checked on both roots. A live target cannot finish; only after K readback do the four original target pages return. The existing boot adoption and restoration remain separate. No cross-root Unit dispatch is claimed. |
| AArch64 owned-Lower peer | `aarch64-guest:kernel-lower-peer`: a real minor starts on the retained boot pair before either owned Lower is installed. With the same fixed Upper, it rejects the Boot claim over K, claims the original T peer, and verifies both native Lower switches, the guarded high stack and the restored frame. The peer returns only after K readback; the minor then restores its boot Lower and the publisher returns the original T pages. This does not run a Unit. |
| AArch64 cross-root Kernel Unit | `aarch64-guest:peer-unit-switch`: a real secondary runs the original Room and one paid Unit on two owned Lower roots under the same retained TTBR1. The shared guarded Dispatcher stack stays valid across both switches. Enter before T readback and ordinary Leave before K readback are rejected. After a real TTBR0 write with confirmation withheld, the publisher checks that both trees remain held and closes the exact peer. The minor keeps the original occupancy until the original K is confirmed; a new occupancy uses the same admission without a fabricated Leave. A fresh Peer and Occupancy also resume the original Unit SP and frame on T, then the original End settles on K. This is cooperative Kernel execution, not User entry or Boot reclamation. |
| Private Kernel Unit stack | `riscv64-guest:kernel-private-stack`, `x86_64-guest:kernel-private-stack`, `aarch64-guest:kernel-private-stack`: regular Cell/View supplies the four-page private stack; actual Guard fault, exact Room preparation before the first Unit instruction, no Leave on withdrawal when a participant closes, restored admission with a fresh occupancy, same frame after yield/re-entry and exact End; retains the mapping and does not Seal |
| Execution | `kernel-guest:execution-lifecycle`: creation, admission, cancellation, exact departure, return, reap and stack reuse on all architectures |
| Kernel preemption | `sign-deadline` on RV64 (Sstc), x86_64 and AArch64 exercises the same Room queue. An expired appointment with Ready work must yield `Recheck`. Each further `Recheck` must have reached its own deadline. The dispatcher keeps the original interval and the four-second service limit. A real timer interrupt must preempt A in its registered span. At the same instruction range, a timer lets cooperative B continue until it yields. A resumes and waits on an empty Copy queue. B fills its single slot and returns; revoking B’s PUSH still allows A to receive the accepted byte under its own PULL, finish and reap. |
| Copy | `kernel-guest:execution-lifecycle` verifies Bytes and sealed Cell payload delivery, inline promotion, original-head recovery, independent receipts and the allocator's original physical refund. |
| Sign | `kernel-guest:sign-tick-grants` exercises independent listener revocation, Cage grant delivery, STOP, withdrawal, closure and reuse. The three architecture-specific `sign-deadline` guests also exercise authorized finite waits. |
| Migration | `kernel-guest:execution-migration`: cross-processor continuation, stack, ABI and stale receipts |
| Sync | `kernel-guest:sync`: collected cases and native synchronization contracts, plus the riscv64 enabled-interrupt contract |
| Participation | `riscv64-guest:execution-participation`: independent occupancies, exact switch-boundary integer registers, Turn/Snapshot, three admitted participants, fourth rejected |
| Interrupt | `riscv64-guest:aplic,plic-sstc,ipi`, `aarch64-guest:gic`, `x86_64-guest:apic-failure,apic-timer,ioapic,ipi`: real sources, claims, timer effects and launch failures |
| Extended IRQ state | `riscv64-guest:extensions-irq-f,extensions-irq-v128,extensions-irq-v256`, `aarch64-guest:sve,sme`, `x86_64-guest:xstate`: actual native capture, handler isolation and exact return |
| AArch64 terminal vector | `machine-observer --test arm-runtime-fault` runs separate EL1h and EL1t faults with an unusable interrupted stack on the installed Runtime. It checks the real vector slot, linked fault PC, undefined-instruction syndrome, original zero SP, guest-originated shutdown and settled QEMU process. |
| RV64 User native Runtime | `riscv64-guest:owned-root` enters User RX code with a RW/NX stack, captures two User traps through the admitted Runtime vector and returns through the original supervisor. With the actual root withdrawn a saved return is rejected. Supervisor text and stack execution, plus writing the guard, fault in User. The first two-word Start v2 argument pair reads its immutable mapped block and an attempted User write faults. A separate context Unit witness rejects continuation after a real Yield replaces its Room occupancy. Neither witness is ordinary User Unit founding or public Call admission. |
| RV64 published User Unit | `riscv64-guest:owned-root` first rejects a non-readonly argument pointer, then publishes a trusted fixed-local User(0x8004) with its exact Cage and Deck. It reads Start v2, issues intrinsic Yield/Recall/Forget and Exit through real ECALL, returns only on the newly occupied dispatch, and reaches the ordinary End and Cage retirement paths. This case covers intrinsic control. The routed calls below use separately provisioned local Users. |
| RV64 routed User calls | In `riscv64-guest:owned-root`, the peer checks paired Route and Receipt publication, Identify, status-only access and retained InspectRoute results. Replayed Submit requests change the supplied handle after success and rejection. The guest checks the original decisions and one execution. |
| RV64 routed Cage and Copy | Two User8004 Units on one Deck in `riscv64-guest:owned-root` use the recovered buffer for Reserve and Copy.Pull. A short InspectReceive leaves the output untouched. Recall checks all 19 words. In the first run neither side calls ForgetReceive or ForgetDelivery. Receiver exit allows receive retirement while the sender can still inspect the delivery. The fixture invokes the ordinary service on an idle Route after receiver exit and after role closure. The next run uses a fresh Provider, reuses the resource supply, explicitly forgets both business results and checks reservation reuse and cancellation. Both runs settle their routes, roles and queue. Route Forget remains separate. |
| RV64 cross-Deck delivery | Two live Decks on different harts share read-only test instructions. The sender has its own writable pages at the same addresses. A same-valued word with the wrong local role is denied without changing the queue head. A register Pull delivers the original 96 bytes into the receiver’s View. The witness checks the sender’s private result and returns its page tables before reusing the hart. |
| RV64 routed Grant and Initial | In `owned-root`, both Users check rejected and accepted Share, Transfer and narrowed Derive decisions. The caller repeats the admitted sequence with unusable replacement addresses, then recalls the original. Only Derive creates a child. Initial binds both products to one exact Open request. A wrong sequence leaves it pending. After ForgetReceive the receiver authenticates the new Route and Receipt with Identify. |
| RV64 routed Payload | In `owned-root`, a full Cage rejects reservation. Exhausting READ records after reservation leaves the original FIFO head and SELECT capacity intact. A retry publishes both Handles. The fixture checks their lifetime, returns both roots and verifies the original physical allocation and range. |
| RV64 routed Sign Wait | The same guest checks admission before and after Room accepts departure, withdrawal and replacement of an independent Recall observer, an already raised Tick, withdrawal on each side of Arm and revocation. Wait can arm after Park publication. A result cannot return before departure. The one-slot fixture exhausts Tick registration and then reuses the same Tock. SR5 will revisit that timing. |
| UEFI production Seal | `aarch64-guest:production-seal` and `x86_64-guest:production-seal` run the permanent dispatcher, ordinary K and first User8004 with read-only Start and Manifest. AArch64 enters EL0 and uses `SVC #0`. x86_64 enters CPL3 and uses `SYSCALL`. The admitted Provider stops after commit and a survivor delivers the original result at admission saturation. The guest also admits the independent construction tables once and reissues the original root page. |
| RV64 User fault without Pager | `riscv64-guest:owned-root` separately publishes a User Unit that faults on an unmapped page. The actual User PC and Page classification appear in its ordinary End receipt; the original Room occupancy, Unit and Cage settle. No fault retry, supervisor fallback or Pager acceptance is claimed. |
| RV64 User Sstc | In `riscv64-guest:owned-root`, each of two User waits ends after a confirmed Sstc stop. The test counts successful native `stop_due` calls separately from ordinary clears and checks that count against the Runtime lease. Each occupancy requires a fresh completion, the expected User PC range and the original stack and registers. |
| RV64 User Sstc and SBI | `riscv64-guest:owned-root` appoints both original sources in the same resident Runtime. The Major waits for User to publish its first wait and for a subsequent Sstc stop before sending SBI. Both captures belong to one Room occupancy. Both lines are masked before mailbox recheck, an older SBI hint is serviced before reentry, and a late hint remains with the original receiver. Retiring the receiver leaves the timer appointment intact until it returns idle. |
| RV64 User Sstc, SBI and PLIC | `riscv64-guest:owned-root` receives actual Sstc, SBI and RTC/PLIC captures under one Room occupancy. The original mailbox arms the RTC after the native software capture, with all reception lines masked. After software retires, the first Sstc stop in the second User wait arms the RTC once. Both RTC deliveries must interrupt their respective User wait loops. The original Claim and late device delivery settle through their own route, and the timer returns idle after PLIC retirement. |
| RV64 shared-root capacity | `riscv64-guest:owned-root`: the Major and three prepaid secondary harts share a real root; the last fence holds Break, Make, and Unmap pending. A hart that claims in Bare joins the edit only after installation and fencing. The owning Custody closes the shared root with another claim still in Bare. The claimant refuses installation; the original tables and pending Protect receipt remain retained until that hart withdraws, after which the Major restores its predecessor and the original pages are refunded. |
| RV64 funded User8004 | `riscv64-guest:owned-root`: one fixed-local User spins on two protected flags until the original Fund Sstc interrupts U mode. Its exact saved frame resumes under fresh Occupancies, preserving native registers across both stops and an intrinsic Yield. Each Leave bills the original Period once, stale settlement fails, and Exit releases the original Unit and Cage. |
| AArch64 shared-root claim during Break | `kernel-guest:boot-handoff` on AArch64: three actual PEs participate in an original Upper root edit. One minor installs and acknowledges Break; a different minor has claimed but not installed the same root. Break and the original table allocations stay pending until this last claimant is closed, refuses installation, and withdraws using its unchanged native boot controls. The installed minor must still acknowledge Make and restore its own predecessor. No Unit or old boot-root retirement is inferred. |
| RV64 exclusive root transfer | `riscv64-guest:owned-root`: the root survives with no installed hart while a different tree fully returns its pages; another hart installs the same physical root, checks its mapping, then returns the original tree. |
| RV64 owned-root round trip | `riscv64-guest:root-round-trip`: the resident minor dispatcher lends its original processor control from one confirmed owned root to a distinct owned root. Actual SATP and different words at the same virtual address confirm the target and the return; an unconfirmed predecessor and detach while installed are rejected. Both original trees are then returned and refunded. The RV64 `machine-observer --test runtime-terminal` also boots this image with `limen.root-round-trip=same` and `limen.root-round-trip=other`. Both install the Panic-equipped Runtime under the first root. For the same supervisor fault, the observer checks a diagnostic SP in the linked Panic stack under that root and the original Emergency diagnostic after switching to the second root. Both terminal runs require guest-originated shutdown and settled processes. This is not yet a cross-root Unit dispatch. |
| RV64 Emergency contention | `machine-observer --test runtime-terminal` boots `riscv64-guest:runtime-panic-ownership` on two harts. In the contention run each Runtime first captures its own software interrupt and then takes a nested supervisor fault with zero SP. The QEMU trace checks both fault PCs and the single winner at the linked Emergency capture. The other hart reaches the Emergency WFI. The winner emits one complete diagnostic and OpenSBI causes the guest shutdown. |
| x86-64 owned-root round trip | `x86_64-guest:root-round-trip`: two allocator-owned PML4s retain the exact original low branch and map one guarded high stack. Reads of actual CR3 and different data at one VA distinguish K → T → K; the stack frame survives both writes, a live target cannot detach, and only the withdrawn target returns its original table pages. This is a native precursor, not cross-root Unit dispatch or Boot-branch retirement. |
| x86-64 owned predecessor and peer | `kernel-guest:boot-handoff` on x86-64: the secondary first installs a real owned K CR3. A direct Boot claim on K is rejected; a new target claim accepts K only through its exact retained original firmware branch. Actual K → T → K precedes peer return; K then returns to Boot and refunds its original table. The ordinary direct Boot peer and delayed leaf edits still run afterward. This is the native claim prerequisite, not cross-root Unit dispatch. |
| x86-64 owned peer and Unit | `x86_64-guest:peer-unit-switch`: a secondary on owned K admits a preexisting Room's Unit using an original T peer and a retained high Dispatcher stack. It rejects Enter before T is installed, including after a real CR3 write whose receipt is still pending. The publisher closes that exact unconfirmed peer with both original trees retained; the minor must read back K before returning the never-entered occupancy without Leave. A fresh occupancy uses the original admission. After actual Enter/Yield, ordinary Leave stays hidden until real K readback. A fresh peer and Occupancy resume the same Unit frame on T; the second return settles the original End on K. Both roots and the old Boot material remain retained. |
| RV64 owned peer and Unit | `riscv64-guest:peer-unit-switch`: an already founded Kernel Unit is occupied by the existing Room on K, installed and actually executed on a separately owned T using its exact paid Peer, and has its original real Leave withheld from ordinary settlement until K is read back. Closing an installed Peer before Enter rejects execution and restores K before returning the same admission with a fresh occupancy and no Leave. A normal Yield settles on K, rejects the old Peer and restores the original stack frame on T with a fresh Peer and Occupancy. Both roots and their original pages are returned. |
| RV64 high shared Dispatcher stack | `riscv64-guest:high-peer-unit-switch`: actual distinct K and T roots map one exclusive resident Dispatcher stack at the same high address, with no low alias. It tests the unmapped bottom Guard and instruction page fault on the RW/NX stack in both native roots, observes the real high SP and preserved stack data, and exercises the same Unit's cross-root Yield and resume. The fixture leaves both roots and the active high stack resident at termination; this is not a production Seal or old-root reclamation test. |
| RV64 funded peer timer stop | In `riscv64-guest:high-peer-unit-switch`, Sstc interrupts a Kernel Unit on T. Leave opens after K readback, and the original Charge settles once. A fresh Peer and Occupancy resume the same frame on T. After the Dispatcher restores K again, retrying settlement with the old Occupancy returns `Gone`. The new Leave and measured interval remain intact for settlement in the same Period. |
| RV64 two-hart bound migration | `riscv64-guest:paired-unit-migration`: a publisher and two designated executor harts use three real Sv39 roots. The original Unit/Deck/admission and private stack survive A → B. B cannot nominate before A settles Leave, even after A restores its K. A foreign root's offer and a returned B offer are rejected. After the publisher closes B’s exact peer with T written but not confirmed, B restores K before returning the unused occupancy, then retries the original admission. B resumes the exact frame, Yields using its own native qualification, and ends on a fresh occupancy; A's old receipt cannot settle B. The delegated fixed-local Unit that follows is refused on B and runs on A. This does not retire any Boot material. |
| RV64 quiescent Deck reassignment | `riscv64-guest:owned-root`: the original hart withdraws without closing its Deck. Its grant and pages survive zero residency, a different hart installs the same physical root using a fresh association, and the stale binding cannot authorize that use. The fixture also refuses withdrawal of live Units and unconfirmed installations. Active Views are outside the admitted scope. |
| RV64 active View withdrawal rejection | `riscv64-guest:view-withdrawal` uses two real harts and no Pager. Withdrawal returns Busy with the original Deck link, SATP and View intact. Both prepaid Room slots execute Units that read the original native mapping; a later Unit reuses a slot. After unmap the same Deck can withdraw and all original pages are refunded. |
| CPU translation | `aarch64-guest:paging`, `x86_64-guest:paging`, `module-guest:lifecycle` on riscv64: retained roots, exact context and actual translation |
| IO translation | `riscv64-guest:iommu`, `aarch64-guest:smmu`, `x86_64-guest:amdvi,vtd`: actual EDU DMA, binding, withdrawal and completion |
| Module | `module-guest:lifecycle`: UEFI strict-NX independent ELF, use draining and retention without withdrawal; riscv64 Sv39/Sv48/Sv57, two processors, dependency-ordered retirement and reuse |

Host models and compiler contracts do not establish native hardware authority.
The riscv64 IPI guest uses the permanent supervisor software trap vector on
the receiving processor. It checks real peer delivery, coalescing, same-layer
return, and masked WFI with pre-wait and post-wait rechecks. The riscv64
execution lifecycle guest receives an IRQ during an occupied Kernel Unit,
resumes the same stack and only then obtains the original cooperative leave
receipt. The Sstc and SBI TIME guests capture actual timer interrupts and
settle the original comparison from the ordinary masked path.

The AArch64 GIC guest installs the permanent EL1h IRQ vector on the receiving
processor before enabling its original Group 1 SGI. It checks the exact
claim and completion, refuses ordinary Turn with idle Sync, and observes
the interrupted stack, IRQ mask, GPR and full-width SIMD continuation after
hardware return. An explicitly paired Generic Timer PPI also uses the
permanent vector, stops the original comparison and completes that GIC
claim. Other GIC cases retain their polling reception checks.

The x86_64 IPI guest installs the runtime table before launching the minor.
Its physical ICR sends exercise the receiving vector's IST stack and exact
xAPIC lease and EOI, including coalescing and a later accepted delivery.
The guest observes restored RSP, RFLAGS, GPR and XMM state and verifies that
Turn rejects the IRQ path while the local Sync supply is idle.
The xAPIC one-shot timer uses that permanent entry and keeps its lease
until the original pending and in-service receipts drain. The ordinary
owner then rearms the same relative countdown.
The x86_64 Host observer uses the same native guest for two separate terminal
runs. It checks a remote xAPIC NMI with an unusable interrupted RSP, and a
processor-generated #DF after the #GP delivery itself faults. Each run records
its own native terminal evidence and process settlement.

## Host-assisted observations

The `machine-observer` package in `../../verify/runner/observe/` uses ordinary Host
libtest and the shared runner library. Its tests require a selected guest
architecture, profile and machine tools. The default runner Host tests do
not select this package. Nested guest Cargo invocations use
`verify/target/observed/` to keep their build lock and artifacts
separate from the outer Host test invocation. Target CI runs up to two
independent Host cases per integration executable. After the Host process
exits, ordinary and Module guest builds reuse this guest target directory.
Each invocation still creates its own evidence directory and launches a new
machine. Cargo discovers all its integration targets with
`--tests`. A small build script derives the observed ISA from the actual
`LIMEN_TEST_TARGET` triple, independently of the Host compiler target.
The Boot Fault suite compiles the common observation and diagnostic tests on
every Host. Its riscv64 backend is compiled only for a selected riscv64 guest
on Unix; other guest architectures do not register that case. This is a
firmware-entry-specific BSS contract, not proof of UEFI early fault behavior.
The full-duration timeout probe remains explicitly ignored in its own test
definition because of its cost; CI names neither case. The outcome Guest
owns transport and nested compiler-collection probes. The observer passes
a bounded [boot input](../../verify/runner/README.md) and checks that all
transport cases in a run share the same image digest. Ordinary synchronization
tests do not contain injected harness failures.

A terminal boot fault cannot execute a normal guest test assertion. The
Boot-owned Host test compiles the ordinary RV64 boot guest via Cargo's JSON
artifact messages and verifies that image succeeds. A second run starts
paused, using GDB over a private Unix socket. GDB stops at the actual linked
entry, writes initialization witnesses into the first and last BSS words,
and watches the first word. Once it has been cleared while the last word
still holds its witness, the test injects an illegal instruction at the
current PC in guest memory. It observes the actual exception registers at the
installed vector, then detaches so the original terminal handler runs.
The Host test compares the complete terminal diagnostic with that independent
machine observation and requires a guest-originated QMP shutdown. The pinned
OpenSBI syscon path does not independently expose the SBI reset reason.
Install `gdb-multiarch` (or set `GDB_MULTIARCH`) for this test.

```sh
LIMEN_TEST_TARGET=riscv64gc-unknown-none-elf LIMEN_TEST_PROFILE=debug \
    cargo test --locked --manifest-path verify/Cargo.toml \
    -p machine-observer --target x86_64-unknown-linux-gnu \
    --test boot-fault -- --test-threads=1
```

If the required normal RV64 boot-handoff run times out, its verdict remains
a failure. The observer retains an exact copy of the linked ELF and attempts
one separate, bounded execution with a read-only GDB snapshot of the
processors and backtraces. The diagnostic process and controller receipts
are preserved under the observer's `stall/` evidence directory; neither
the diagnostic run nor a debugger connection replaces the failed verdict.

The unchanged ELF's hash, machine observation, controller transcript and run
receipts establish the fault test. It does not match instruction encodings,
modify production startup code or produce a patched ELF. Unlike ordinary
guests, this test asserts external terminal evidence because its expected
outcome prevents in-guest completion.

### Execution stack evidence

The execution-lifecycle guest observes the original Major after its one-way
handoff and the actual local Dispatcher after its creation, control, delivery,
wait and retirement workload. Both use their existing stack extents; no
capacity is raised for the measurement. The watermarks are observed touch
limits (including the original live-frame guard), not static worst-case
bounds or measurements of separate Unit and trap stacks.

### Zero-native Nest

The `zero-native` Test is an independent single-processor guest because its
original allocator window and eight-node supply are distinct from the ordinary
five-node Boot contract. It publishes and retires zero- and one-Context logical
Nests using actual typed record and edge pools, verifies original refunds, and
reports per-instance storage, shared pool pages, shared fixture storage and the
allocator backing extent separately. Its stack watermark reports observed
stack touches, not a bound on unexecuted paths or untouched reserved frames.

Select `--test zero-native` in the native guest command for a focused run.
Ordinary Boot no longer selects this scenario through an environment variable.

## Native benchmarks

Benchmark bodies live in the owning domain under `server/benches/`. Final
benchmark image roots live in the portable or actual ISA-specific image
Package's `benches/` directory. The corresponding correctness roots live
in `tests/`. Cargo's native target kind selects execution purpose, not a
feature that recompiles a Test as a Bench. Each root declares exactly one
purpose to the shared guest startup and completion contract. A shared machine
declaration can be used by both roots; a machine does not own either workload.

For Sync, `verify/image/machine/sync.rs` declares the one four-processor
platform. `verify/image/tests/sync.rs` consumes the collected correctness
contracts, and `verify/image/benches/sync.rs` consumes the measurement body
and its actual machine observation. The latter owns the additional x86_64
minor-start preparation. Neither root imports the other purpose's body.

The direct Kernel dependency publishes the image format, handoff and, for the
fixed ELF layout, its linker script. All ordinary images use the same build
entry, linker, startup, machine preparation, process settlement and completion
contract. Tests and benchmarks execute in separate boots.
No separate benchmark Package, workspace or lockfile is required.
The portable image Package discovers `clock`, `sync-local` and `sync`
as ordinary Cargo Bench targets. The first two use the same one-processor
machine declaration in `server/benches/metal/machine/local.rs` and common
live qualification in `server/benches/metal/machine/mod.rs`.
The admitted sources are the RISC-V timebase, the AArch64 architected virtual
counter checked against CNTFRQ_EL0, and q35's original ACPI-described HPET
with retained UC access and actual enable/readback. The HPET measures
the x86_64 q35 workloads; this is not an invariant TSC measurement.
The Sync owner uses two machine topologies:

| Image | Active processors | Measurement series |
| --- | --- | --- |
| `sync-local` | 1 | `leaf-local`, `turn-local` |
| `sync` | 4 | `leaf-shared`, `turn-shared` |
| `sync` | 2 of 4 | `atomic-alternating`, `leaf-alternating`, `turn-alternating` |

The local workload increments a protected word on a one-processor machine.
The shared workload qualifies four enabled processor identities from the
retained description and starts three actual minors using SBI, PSCI or xAPIC.
Each launch waits for its original minor's entered-and-ready receipt before
the next launch; in particular the x86 SIPI page is not rewritten early.
Workload slots are independent of hardware identities. Every batch retires
all participating operations and matches the exact aggregate count. After
the final batch, each minor acknowledges workload retirement and parks
until whole-machine termination; no physical CPU-off claim is made. The alternating workload
passes an explicit atomic baton between two processors; the other two processors
remain inactive in the fixture. These durations include the baton and
synchronization costs, not an isolated measurement of MCS queue handoff.
The atomic alternating series provides a comparison, not a value to
subtract mechanically.

```sh
target=riscv64gc-unknown-none-elf
config="target.$target.runner=['$runner','bench','--evidence-root','/tmp/limen-bench']"
cargo -Z panic-abort-tests --config "$config" bench --locked \
    --manifest-path verify/Cargo.toml -p kernel-guest \
    --target "$target" --bench clock
```

Use a fresh evidence root. Replace `--bench clock` with `--bench sync-local`,
`--bench sync` or `--benches`. The distinct Sync Test is selected by
`cargo test ... -p kernel-guest --test sync`, not by a feature.

For all benchmark images, select the portable Package and the selected ISA's
Package. Cargo discovers any ISA-specific Bench targets that actually exist.
The Runner verifies that each new artifact is both a Cargo Bench target and
a measurement-purpose executable:

~~~sh
mkdir -p /tmp/limen-set
cargo -Z panic-abort-tests bench --locked --no-run --message-format=json-render-diagnostics \
    --manifest-path verify/Cargo.toml \
    -p kernel-guest -p riscv64-guest \
    --target "$target" --benches > /tmp/limen-set/artifacts.jsonl
"$runner" bench-set --artifacts /tmp/limen-set/artifacts.jsonl \
    --evidence-root /tmp/limen-set
~~~

The runner records the exact measurement image set and digests in
`selection.json` before starting any machine. A Test-kind or Test-purpose image,
an incomplete Cargo build, or an empty benchmark selection is an error.
All selected benchmarks are attempted even if an earlier measurement fails.
The ordinary Test targets are not selected or built by this invocation.
The independent Module image Package is not selected by Bench.
Cargo discovers the actual harness artifacts; no list of workload functions
or test names is used to select measurements.

The clock and local Sync benchmarks use 1,024 warmup iterations and nine
batches of 16,384 operations. Each shared Sync series uses 512 warmup
iterations and nine batches of 4,096 operations per participant.
The measurement record includes the observing processor, admitted frequency,
number of series, active participant count, aggregate warmup and measured
operation counts, and raw batch durations in nanoseconds. All series must
be present, distinct and complete. Reporting occurs after measurement.

Duration includes loop and boundary ordering overhead. Shared durations
also include the start gate and completion wait. Divide the aggregate
operations by elapsed time for batch throughput; do not interpret that
quotient as individual acquisition latency or a physical hardware cycle
count. The clock smoke benchmark is not a calibrated estimate of one
instruction's cost.

The bench runner first requires native completion and clean process
retirement, then checks that the declared measurement series is complete.
Only then is `measurement.json` written. Missing or malformed measurements
fail the benchmark invocation even if the guest completion verdict is pass.
QEMU data are emulator observations, not physical hardware results; no
performance threshold is a correctness criterion. The independent Bench
workflow builds only Cargo Bench targets and executes the discovered
measurement-purpose images with Cargo's optimized bench profile on riscv64,
aarch64 and x86_64, currently selecting the same three measurement images.
It has separate triggers, concurrency, job results and evidence artifacts.
It runs automatically on pull requests changing benchmark code, benchmark
entries, shared machine declarations, or shared build and execution facilities. Ordinary Test-only
entries and Kernel source changes do not trigger measurements. Ordinary pushes do not
automatically run measurements; select a revision
with workflow dispatch once the workflow is on the default branch.
Target CI runs correctness tests only. Both workflows
share the pinned QEMU and Rust preparation scripts in `../../verify/runner/ci/`, but
neither workflow depends on the other's verdict. Check still validates
shared infrastructure, including Host tests of measurement parsing.
A failed counter, topology or minor-start admission is a failed
measurement invocation, not a skipped workload or fabricated sample.
x86 startup retains the existing fixture's firmware-calibrated APIC delay;
the measurement itself uses the admitted HPET, not that calibration.

### Descriptive comparison

Each completed image writes `summary.json` alongside its raw measurement.
The Bench workflow records `benchmark-context.json` with shared execution
inputs, compiler, profile, target, QEMU binary digest, and observed Host
CPU and OS conditions. Each benchmark image records its own `workload.json`
from Cargo's Rust dependency-information file, including the source hashes
of that image's entry and owner-local measurement modules. Shared inputs
remain conservative, but unrelated benchmark images do not share a
workload identity. Record from the same unchanged checkout as the build.

Extract two successful Bench artifacts and run:

```sh
"$runner" compare /path/to/baseline /path/to/candidate
```

Comparison first requires complete artifact evidence for the exact selected
image set, including matching image digests, and compatible shared
execution context. It compares only matching series with equal local
workload inputs, firmware, platform, sample count and other series
definitions. Added, removed or changed workloads appear under
`uncompared` without a ratio. Series in the same image share an identity
because their execution can affect one another. No comparable series is
a failed comparison. Statistics are recomputed from raw measurements;
candidate-to-baseline median duration ratios remain descriptive.
Different source and image revisions are allowed and identified. Equal
recorded conditions do not establish identical host scheduling or CPU
frequency. These are descriptive observations, not statistical significance
or a performance gate.

See [Runner](../../verify/runner/README.md) for the execution and evidence boundary.

## Native x86 Linux TSC checks

These opt-in Backend tests require Linux permission to read the TSC, stable
affinity and a real invariant rate from CPUID.15H or the qualified KVM timing
leaf. Choose an eligible CPU for the first check and a pair with synchronized
counters for the second. Run from the repository root.

```sh
RUSTFLAGS=-Dwarnings taskset -c 0 cargo test --locked -p metal-x86-64 pinned_native_tsc_providers -- --ignored --nocapture
RUSTFLAGS=-Dwarnings taskset -c 0,1 cargo test --locked -p metal-x86-64 paired_native_tsc_handoffs -- --ignored --nocapture
```

The first check rejects ordinary admission without a Limen entry. It then
uses the pinned Linux thread as the verified execution scope for
`Clock::from_register` and `sample_at`, exercising two native delegates of
the actual Backend register. The second checks 2,048 ordered exchanges on
two separately pinned workers. Each keeps its Clock local. Equal rates and
nondecreasing raw counts cover only these observations. Positive ordinary
UEFI admission, calibration and bounds on cross-processor skew still require
independent evidence. The q35 rejection fixture remains mandatory.
