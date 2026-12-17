# CPU boot

## Major handoff

The firmware or loader enters one major CPU. The trusted image provides its
boot stack and local storage with a fixed Sync node supply. Metal enters
the supplied stack, masks interrupts and installs the architecture's terminal
vectors. All three backends then enter the shared Metal admission path.

Common major admission checks the hardware stack pointer against the reserved
range, reads back the installed CPU state and compares the CPU identity with
the supplied ID. The selected firmware adapter validates its input. Metal
validates both stack ranges against the image under the original trusted
identity mapping. A rejected handoff uses early diagnostics and requests
failure shutdown.

The image supplies its receiver, stack, local storage and retained description
storage through `boot::treaty::BootMaterial`. Once the local executor is
installed, the trusted initial entry delivers one `Admission` to the receiver.
Its `major` field carries the processor-local `processor::treaty::InitialEntry`.
The trusted caller must deliver this qualification exactly once. The Server's
`Boot::take_major()` moves it out once, independently of the root Cage seed.

Standalone inspection images may construct a `Boot` view.
The two-processor Server profile selects
[`boot::major`](../server/src/entry/boot/major.rs). It freezes the complete
retained windows before publishing the root Cage and installing the native
root. The machine borrows the admitted facts and carries a single successor
across the switch.

[Founding](../server/src/entry/boot/founding.rs) establishes the Room, K,
U, the initial work Unit and their execution service. The Server closes
the argument writer before waking the [peer](../server/src/entry/boot/minor.rs).
Each processor has a 64 KiB resident dispatcher stack (`stack::DISPATCHER`).
The peer enters on its dispatcher stack and retains its launch record. The
major switches from the image's 128 KiB boot stack (`stack::BOOT`) to the
dispatcher stack in slot zero. Once the original frames are gone, the
[Seal handoff](../server/src/entry/boot/seal.rs) arms that same boot storage
for secondary panic and seals the Room. The major gives K its first Submit
work and releases the peer. Both attach to the same
[ordinary dispatcher](../server/src/units/dispatch.rs).
Only the machine adapter supplies hardware retirement evidence.
[Boot Treaty](../metal/src/boot/treaty/mod.rs)

The first service remains Execution. An image can supply
[`Service::delivery`](../server/src/units/dispatch.rs) as an additional
service. Its [startup material](../server/src/units/delivery/startup.rs)
fixes the queue generation, a PULL-only grant, storage for three independent
role issuers and a disjoint peer Cage. The image owns the peer, the directory
and the original grants. It must supply empty storage and enough records
before founding. The image receives the opposite endpoint through `Peer`
and is responsible for opening and servicing its Route.

An image can instead use `Service::paired` with a [Loader](../server/src/units/loader.rs)
destination and a private User root. In this form `Startup.peer` is `()`.
The Loader creates the opposite Cage and retains its only owner. Each
partner needs one more Unit record, stack and STOP grant, two grants for
its Route and Receipt, and four local handles including the business pair.
The trusted Start writer receives only that User's handles and Route.
It must finish writing the correct private mapping before any processor
can enter the User. The image retains the frozen leaves and switch paths
until the Loader returns the root.

Only the original dispatcher takes the dormant Loader products. It waits
for the first User's committed admission so that the partners cannot use
the last Room position needed by K. The observed sequence confers no
rights. Each partner still goes through ordinary Submit, Enter and End.
The dispatcher services both Routes independently, even if one is busy.
In this mode `Peer` reports the installed endpoint to its owner. The image
must not open a second Route for it.

Start v2 retains its wire layout. Work handles come first. In service order,
each delivery endpoint appends two local handles, Receive and Branch for
Cage, or Pull and Deliver for Copy. Each service also requires its normal
Route and Receipt pair. With six available Handle positions, one Execution
and one delivery endpoint fill the extended first Cage. These images have
no Work handles and use Bytes. Grant, Initial and Payload acceptance uses
separately funded Users in `owned-root`.

The original dispatcher services the delivery endpoint and advances
abandoned results on idle turns. End removes the first binding. Its owner
then advances both the private root and the first Cage until each has
returned. Releasing the local Deliver handle permits the final delivery
registration to retire. The peer and the owner of each published root
retain their independent duties. For a paired User the Loader closes its
Cage and retires its STOP grant, stack and private root. The owner retains
the responsibility for shutting down resident services and reclaiming their
Route and Receipt grants, role issuers and queue.

A buffered startup call needs a supported User copy backend. On RV64
`appoint_boot_buffers::<N, O>` fixes the exact input and output starts and
word bounds on separate retained pages. For a root received through
`DeckSlot`, the local owner can make the same appointment after installation.
Both paths publish once on the original source association. A rejected
appointment returns its empty slot and leaves any existing positions intact.
The owner retains the initial leaves until the last native use returns.
The original two- or six-word input
and five-word output entry points remain available. The dispatcher checks
the advertised output capacity against the appointment before admission.
Resumed output checks the original Unit and mapping again. Ordinary User
buffers continue to require their live Views.

On RV64 the image links its materials with `limen_riscv_major!` and supplies
the protection, local registers, SBI transport and MMU operations selected by
its Platform. It selects local interrupt registers with
`limen_supervisor_interrupts!`. An Sstc comparator provider is selected
independently by `Timer::admit_sstc<R>` when that timer is admitted.
OpenSBI enters one major Hart. The entry loads the linked stack pointer and
installs the diagnostic vector, then clears BSS using registers alone before
calling Rust.
UEFI images define `limen_processor_registers!` and bind one translation
provider with `limen_arm_translation!` or `limen_x86_translation!`. RV64
selects its provider through `limen_riscv_translation!` at major entry.
Each selection covers observation, root preparation, actual installation
and local maintenance together. The QEMU Server images bind device
ordering through `limen_device_barrier!`. RV64 and x86_64 bind their
[executable RAM writer](memory-maintenance.md#executable-ram-publication)
with `limen_instruction_publication!(machine::ImagePublication)`.
AArch64 uses `limen_cache_publication!(machine::CacheMaintenance)` to bind
the writer and export a matching two-operation `PublicationSet`. The writer
uses the provider's `instructions` operation. This does not redirect native
Backend calls: SMMU table publication and startup-record cleaning retain
their own selection. Supply exactly one writer when publishing code; the
full macro already defines it. See the [actual publication paths](memory-maintenance.md#publication-selection).

The RV64 major construction macro lives under `metal::boot::assembly`.
It selects the Image's providers and defines its original resident materials;
`BootMaterial`, `Admission` and the UEFI handoff remain in `boot::treaty`.
The root `metal::limen_riscv_major!` path and the hidden Treaty type aliases
remain available. The macro uses the canonical Processor entry and SBI types.

Processor selection macros live under `metal::processor::assembly`; the
RV64 supervisor register selection lives under `metal::interrupt::assembly`.
Their root macro paths remain available. The former hidden Processor treaty
helpers now belong to `processor::assembly`; native entry code uses
`processor::entry::{PANIC_OFFSET, SECONDARY}`. Runtime boot materials and
`arm_secondary` remain in the treaty because Server consumes them directly.
Rebuild native providers and their Images together after changing helper paths.

MMU selection macros live under `metal::memory::mmu::assembly`; executable
RAM publication macros live under `metal::memory::access::assembly`. The
root macro paths remain available for existing Image sources. These modules
only select a static provider. The provider contracts remain with the native
MMU and cache owners; ordinary consumers continue using `mmu::treaty`,
`mmu::internal` and `access::treaty`. The former hidden Treaty aliases
`El1Operations`, `SupervisorOperations`, `LongModeOperations` and
`PublicationSet` are removed. Direct adapter authors use their existing
canonical paths in `mmu::{arm,riscv64,x86_64}` and `memory::cache`.

UEFI hands off its statically supplied `BootMaterial`.
AArch64 images select the native major and minor EL1 entry with
`limen_arm_startup!(metal_platform::qemu::machine::El1Startup)`. This selection
uses the original Server launch record. The Backend captures the EL1
controls and cleans the released record before the Server requests PSCI wake.
AArch64 images select the terminal vectors and fault-register readback with
`limen_arm_terminal!(metal_platform::qemu::machine::El1Terminal)`. The Server supplies
the original emergency stack claim and diagnostic reporter.
They bind the AAPCS64 continuation, EL1 IRQ frame and EL0 integer entry with
`limen_arm_execution!(metal_platform::qemu::machine::El1Execution)`. The Server supplies
the original IRQ stack, dispatch and return authority.
AArch64 images select the GIC Group 1 CPU registers with
`limen_gic_cpu_registers!` and the original virtual timer comparator with
`limen_virtual_comparator!` when using those mechanisms. They select the EL1
root registers and sealed Lower transition bytes with `limen_arm_translation!`.
x86_64 images select the local APIC register operations with
`limen_xapic_registers!`. Each
stack must be positively sized, 16-byte aligned and sufficient for the
trusted caller's actual frames. HSM starts minors only after the major handoff.
The stack resides in the
reserved image range. Any later return of early physical memory requires a
runtime stack handoff, departure of its old users and translation retirement.

`BootMaterial` reserves one image-resident slot for the parsed DTB, CPU and
ACPI descriptions. The firmware adapter prepares it once. The full slot
must lie inside the retained image and outside both startup stacks.
Independent borrows keep the lifetime of the original descriptor bytes.
The UEFI ACPI reader is used during parsing and is gone before delivery.
The backing DTB, ACPI and memory-map ranges retain their own retirement
conditions.

## Original local interrupt reception

The native local register addresses the whole supplied resident storage, not
an inferred address of a particular field. Every backend includes the shared
Executor there. RV64 additionally has the original interrupt-owned delivery
record for that processor; no other processor can consume it. Both Major and
Minor install this same kind of native storage.

Boot does not own or transport interrupt reception lines. RV64 consumers call
`Supervisor::take()` directly from their admitted ordinary local context.
The actual processor and global mask must match; both timer and external lines
must be disabled. Rejected preflight leaves the original record available.
Successful admission consumes it once; repeated admission rejects, even after
the returned lines are dropped. Line disposal does not establish retirement
of the original controller, comparator or pending effects.

## Minor launch

Through the Processor Treaty, the launch owner selects a known inactive CPU
and constructs a resident `processor::treaty::LaunchRecord` with exclusive
stack and local materials. Its private `LaunchInput` holds the target ID,
stack pointer, applicable root, entry and argument for this attempt. The
backend publishes the prepared record before issuing the wake. The image,
supplied materials, launch record and required mappings must stay resident.

The target observes publication and checks its identity before claiming the
record. On its own stack it verifies the CPU ID, stack pointer and exception
entry. Only then does it publish `Ready` and invoke the supplied entry.
`LaunchRecord::ready()` observes this local transition. The Server's
[`Launch` directory entry](../server/src/entry/boot/minor.rs) borrows that
same record and tracks arrival and release separately. The peer can be
ready before it becomes resident or attaches to the Room.

A definitive rejection releases the record for retry. An unconfirmed xAPIC
delivery keeps the record, trampoline, GDT and mappings reserved because the
minor can still enter. [Launch state and safety contract](../metal/src/processor/executor/startup/minor.rs)

## Adding a backend

AArch64's [native startup](../metal/aarch64/src/processor/startup.rs) uses
the Image-selected [entry contract](../metal/src/processor/entry/arm/mod.rs).
Its Minor entry acquires and claims the Server's original publication
using the supplied layout, then branches on the supplied stack.
The [RV64 startup](../metal/riscv64/standard/src/processor/startup.rs)
owns the SBI entry and HSM trampoline. The
[x86_64 startup](../metal/x86_64/src/processor/startup.rs) owns the UEFI
stack transfer, hardware identity check and SIPI reset entry.
Keep each native entry's instructions and operands in its Rust naked function.
Refer to Rust-owned entries and storage with `sym`, sizes and offsets with
`const`, and align the function when required by the CPU. Export a fixed name
when an external consumer requires it, as the RV64 ELF linker does for `_start`.
The native build selects its image format separately from the handoff;
`metal/src/boot/image/elf/` owns the fixed linked extent, major stack and
readable input window. UEFI supplies its resident PE/COFF extent through the
actual loader, not an additional ELF-style linker script.

Platform Handoff interprets SBI and UEFI inputs and retains their original
descriptions. Boot composes those facts with the verified machine entry.
The shared [Major](../metal/src/processor/executor/startup/major.rs)
qualifies the initial stack. Both paths use the shared
[entry checks](../metal/src/processor/executor/startup/entry.rs) and the
selected ABI adapter to install the local environment. Each backend supplies
the native register operations in `processor/local.rs` and the mask and
restore operations in `processor/protection.rs`. The shared
[protection contract](../metal/src/processor/protection.rs) retains the
outer window's original mask across nested windows.

[EntryControl](../metal/src/processor/treaty/entry.rs) defines the native representation,
initial profile requirements and actual readback. Startup and ordinary
admission retain the independent stack and installed-control checks. The
LocalAddress contract names the original resident storage, while
LocalRegisters adds trusted installation and actual stack observation for
native images only. Host provides its real controlled local address without
inventing machine registers. Neither entry contract infers a missing native
CPU identity or replaces firmware identity qualification.
Processor owns the resident minor
launch and the local execution environment. Execution Terminal owns the
terminating exception vectors and emergency stack. The handoff
carries the platform's terminal output and reset operations into Execution.
The common Metal package decodes DTB and ACPI and provides the UEFI
loader. The RV64 and AArch64 backends supply SBI and PSCI transports,
respectively. Platform selects the services, device addresses and startup
resources for the image.
[Platform contracts](platforms.md) · [Early exceptions](exceptions.md)

## Mapped storage

A physical extent is a coordinate, not a Rust pointer or an access grant.
The actual mapping owner supplies an exclusive `memory::access::treaty::ram::MappedRange` with
valid storage and physical correspondence for the entire borrow.
`MappedRange::split` takes a strictly interior `ByteLength` and consumes the
original borrow to produce two disjoint borrows of the same backing storage.
An invalid offset returns the original borrow. Root reservation retains the
selected mapping and accounts for its whole reserved granules.

Entry checks retirement evidence and organizes RAM before it hands Allocator
the permanent `RootStorage` and the resulting `RegionDescription` values.
Allocator validates the root layout, reserved supply and initial receivers
before Entry consumes the mapping. A delayed region is admitted through the
original owner's `Retirement::grant` and its unique allocator `Grant`.

The image supplies `Geometry` and `Memory` through `Platform::reserve`.
Major freezes Shared, checks the disjoint early ranges and establishes one
`Arena`. Its Allowance backs table pages and the Deck and Cell record pairs.
The image transition receives a bounded `Tables` supply. It contributes
native bridge ranges and controls while Server retains the original Cage.

`Tables::kernel` reserves the occupied Shared and bridge prefixes together
with any explicit private paths. Major binds the frozen plan and protected
physical range to the original table supply. Bridge pages cannot enter
Shared holes, alias protected backing or change the rights or memory
attributes of existing mappings.
`Tables::user` uses the same directory for the first User and later Loader
products. Distinct prefixes, branch fanout and the remaining page supply
are checked before issue. `Successor::activate` retains Usage before the
native switch and publishes the installed Kernel Nest and Deck. An
unconfirmed installation cannot enter ordinary dispatch.

Boot can supply a permanent `InitialSpend::for_page_tables` spending position.
Its trusted issuer supplies the actual Allowance, request-size bound and
alignment bound. It accepts the PageTable purpose and records a read/write
ceiling for first access. The issued Plot carries the original slot
through take and return. Cell publication must revalidate the live holding
and the actual receiver. Metadata, boot reservations and allocations
created by conversion have an empty first-access ceiling.

An Internal root's `TableStore` reserves its own stable identity before
native publication. It accepts the original mapped allocation and a
resident `CellSlot` jointly with the live page-table issuer. That commit
gives the private construction one typed Pend. The store consumes that
holding when the Cell's prepared access becomes accepted. The original
read/write ceiling covers initialization to invalid descriptors. A root
withdrawn in this private state returns its exact allocation through the
normal prepaid Allocator receipt. Native root installation requires a
separate effect and retirement contract.

An owner starting with a raw pointer from the original identity mapping can
use `MappedRange::from_identity`. It checks both machine-width endpoints,
nonempty slice length and the base address before borrowing. It derives the
slice from the supplied pointer. The owner must already hold the complete
writable RAM range and preserve exclusive access, mapping and attributes
for each derived use.

For ordinary issued material, `utils::allocator::treaty::MappedStorage::prepare` combines
the unique Plot and its exclusive mapping. The complete physical
ranges must match; equal ranges or lengths alone do not prove the original
allocation generation or the real mapping. Its unsafe boundary requires
that independent evidence from the actual owner. A failed pair returns
both original inputs. Pool installation consumes the pair only after all
directory, layout, capacity and original Return checks succeed. It retains
the actual source and mapping lifetime, and does not treat software closure
or an address as proof of retirement. No arbitrary slice or implicit global
heap is accepted by the Pool.

The three boot fixtures use their actual reserved or issued RAM and the
original machine mapping. Each verifies native access at both ends of a
Pool group's original allocation and repeats the check after the same range
is issued with a new generation. Their evidence covers major-CPU data
access. Executable material, table publication, successor roots and
firmware CPU/DMA retirement have their own target checks.
