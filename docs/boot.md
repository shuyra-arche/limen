# CPU boot

## Major handoff

The firmware or loader enters one major CPU. The trusted image provides its
ordinary stack and local storage with a fixed Sync node supply. Metal enters
the supplied stack, masks interrupts and installs the architecture's terminal
vectors. All three backends then enter the shared Metal admission path.

Common major admission checks the hardware stack pointer against the reserved
range, reads back the installed CPU state and compares the CPU identity with
the supplied ID. The selected firmware adapter validates its input. Metal
validates both stack ranges against the image under the original trusted
identity mapping. A rejected handoff uses early diagnostics and requests
failure shutdown.

The image sets a typed receiver in `MajorMaterial`. Metal delivers the owned
`Admission` directly to that receiver once. Standalone inspection images may
construct a `Boot` view. The two-processor Server profile selects
[`boot::major`](../server/src/entry/boot/major.rs). It freezes the complete
retained windows before publishing the root Cage and installing the native
root. The machine borrows the admitted facts and carries a single successor
across the switch.

[Founding](../server/src/entry/boot/founding.rs) establishes the Room, K,
U, the initial work Unit and their execution service. The Server closes
the argument writer before waking the [peer](../server/src/entry/boot/minor.rs).
The peer waits on its original Minor. The major switches to its own Minor,
[seals the Room](../server/src/entry/boot/seal.rs), gives K its first Submit
work and releases the peer. Both attach to the same
[ordinary dispatcher](../server/src/units/dispatch.rs).
Only the machine adapter supplies hardware retirement evidence.
[Boot Treaty](../metal/src/boot/treaty/mod.rs)

On RV64 the image links its materials with `limen_riscv_major!` and supplies
the protection, local registers, SBI transport and MMU operations selected by
its Platform. It selects local interrupt and Sstc registers with
`limen_supervisor_interrupts!`.
OpenSBI enters
one major Hart. The entry loads the linked stack pointer and installs the
diagnostic vector, then clears BSS using registers alone before calling Rust.
UEFI images define `limen_processor_registers!` and bind one translation
provider with `limen_arm_translation!` or `limen_x86_translation!`. RV64
selects its provider through `limen_riscv_translation!` at major entry.
Each selection covers observation, root preparation, actual installation
and local maintenance together. AArch64 also binds `limen_cache_publication!`.
UEFI hands off its statically supplied `MajorMaterial`.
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

Major material reserves one image-resident slot for the parsed DTB, CPU and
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
and constructs a resident `Minor` with exclusive stack and local materials.
The major writes the target ID, stack, entry and argument, publishes the record,
and asks the backend to wake the target. The image, supplied materials, launch
record and required mappings must stay resident.

The target observes publication and checks its identity before claiming the
record. On its own stack it verifies the CPU ID, stack pointer and exception
entry. Only then does it publish `Ready` and invoke the supplied entry.
`Minor::ready()` observes that transition.

A definitive rejection releases the record for retry. An unconfirmed xAPIC
delivery keeps the record, trampoline, GDT and mappings reserved because the
minor can still enter. [Launch state and safety contract](../metal/src/processor/executor/startup/minor.rs)

## Adding a backend

AArch64's [native startup](../metal/aarch64/src/processor/startup.rs) uses
the Image-selected [entry contract](../metal/src/processor/entry/arm.rs).
Its Minor entry acquires and claims the Server's original publication
using the supplied layout, then branches on the supplied stack.
The RV64 and x86_64 startup instructions currently live under
`metal/src/processor/executor/<arch>/`.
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
Processor's shared Executor `startup/major.rs` qualifies the initial stack;
`startup/entry.rs` rechecks and installs the local environment for both
startup paths using `<arch>/entry.rs`. Each selected Executor backend has
separate `entry.rs`, `local.rs` and `protection.rs` for the native entry
controls, local address/stack, and original mask restoration. The shared
protection retains the exact native Mask across nested windows. The native
mask and restore operations implement the Processor-scoped Masking trait in
`processor/treaty/protection.rs`; the selected implementation supplies its
associated mask type statically. Other domains use the admitted Protection,
not its raw native operation contract.
`processor/treaty/entry.rs` defines EntryControl: the native representation,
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
DTB and ACPI are owned by Platform Description.
SBI, PSCI and UEFI operations are owned by Platform Firmware. The platform
image supplies device addresses and startup resources.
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
