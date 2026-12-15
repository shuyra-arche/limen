# Platform contracts

Limen builds a kernel library for a supported image profile. The trusted image
supplies board resources and retains the storage needed for the common handoff.
[CPU boot](boot.md) · [Boot handoff test image](../verify/image/tests/boot-handoff.rs)

The build selects the initial entry protocol separately from native firmware
call support. `limen_handoff` selects the SBI or UEFI entry and the facts retained
there. `limen_firmware="sbi"` compiles the native SBI protocol; the running
firmware's BASE probe still determines which services can be called. A UEFI
loader handoff does not declare UEFI runtime-service availability. Image format,
linker metadata and cooperative execution retain their own build selections.

## Publication and ordering

RAM and register windows share checked byte-offset geometry. A successful
split retains the original RAM borrow or the device mapping respectively.
The [RAM writer](../metal/src/memory/access/treaty/ram.rs) publishes exactly
the selected virtual slice. Every executing processor still owes its own
fetch synchronization.

| Consumer | Selected operation | Remaining responsibility |
| --- | --- | --- |
| `MappedRange::publish_image` | Image writer, or `Publication::instructions` for a full Cache binding | Synchronize fetch on each executing processor |
| Explicit `PublicationSet` user | The chosen table entry for instructions or device walkers | Retain the admitted RAM domain and writer exclusion |
| Arm SMMU table and CPU launch | Native [Cache](../metal/aarch64/src/cache.rs) clean to coherency | Observe the original controller or processor |
| RV64 coherent Sv39 device table and MMIO users | Image [device barrier](../metal/src/memory/access/treaty/register.rs) | Confirm the command or drain at its original controller |

The Arm instruction writer cleans to unification. Replacing an Image writer
leaves direct native cache calls and the device barrier independently selected.

## RV64 virt with OpenSBI

The `riscv64-virt-plic` feature exposes the PLIC and Sstc wiring. The
`riscv64-virt-aplic` feature exposes direct APLIC delivery with ACLINT and the
SBI timer path. An image chooses one of these configurations independently of
which modules its Cargo graph makes available. The native fixtures qualify the
actual interrupt and timer inputs through the firmware description and hardware.

An OpenSBI image supplies `KERNEL_LOAD_ADDRESS`, `DTB_WINDOW_START`,
`DTB_WINDOW_END` and the typed Admission receiver in `BootMaterial`.
The selected ELF layout provides the final image and BSS bounds. The Rust-owned stacks
live in ordinary writable image storage. Firmware enters `_start` on the sole
boot hart in supervisor mode with Bare translation, the hart ID in `a0` and the
physical DTB address in `a1`. Metal masks supervisor interrupts, disables
floating-point and vector state, installs the direct trap vector and clears BSS.

The image defines `DTB_WINDOW_START..DTB_WINDOW_END` as a half-open identity
window whose storage is readable in supervisor mode. Supply it from the trusted
board configuration. The OpenSBI pointer names a stable, initialized DTB in
that window. Keep that storage immutable and disjoint from the image. The
128 MiB QEMU fixtures use `0x80200000..0x88000000`, excluding the firmware
prefix. Limen checks the header read and the complete declared extent against
the configured window before reading the rest of the tree.

`Boot::dtb_memory` returns the parsed memory description on this path. It
exposes RAM from enabled root memory nodes and reservations
from both the FDT reservation block and static `/reserved-memory` children.
It preserves `no-map` and `reusable` and rejects an enabled reservation whose
address must still be allocated. The parser accepts one- or two-cell addresses
and sizes, at most 32 levels, 16 RAM ranges and 64 reservations. OpenSBI
admits at most 256 KiB of DTB bytes from its readable window.
Capacity, malformed geometry and unsupported memory descriptions
fail before the handoff. Later startup stages compare the descriptions with
live image and hardware exclusions before admitting any range to Allocator.

Admission also requires the SBI debug console and system reset extensions.
Boot checks the firmware Hart against the enabled description and queries
its actual SBI HSM status when firmware provides that extension. An enabled
CPU node can supply source-scoped MMU mode and ISA extension facts. The
`/cpus` node can supply a timebase frequency. Boot exposes the independently
probed SBI HSM, TIME and IPI extensions. [Service admission](../metal/src/firmware/treaty/sbi.rs)
keeps a failed extension probe separate from an absent extension. A failed
BASE version check prevents admission of the set. A minor starts through SBI HSM
with its resident record in `a1`.
[RV64 entry](../metal/riscv64/standard/src/processor/startup.rs) · [SBI](../metal/riscv64/standard/src/firmware/sbi.rs)

## UEFI loader

The two UEFI test images share a loader. OVMF loads `EFI/BOOT/BOOTX64.EFI` on
q35 and AAVMF loads `EFI/BOOT/BOOTAA64.EFI` on virt. The loader captures board
inputs, exits Boot Services with the final memory map and calls
`metal::platform::boot::treaty::major`. It keeps the handoff, firmware allocations, loader stack
and identity mappings reserved. It supplies optional post-exit output and
shutdown callbacks. The loader supplies the actual descriptor bytes, stride,
version and a configured descriptor-count limit. After entry, the common
UEFI adapter checks every physical range, rejects zero page counts, arithmetic
overflow and overlapping descriptors, and exposes an immutable FirmwareMap.
The [map](../metal/src/firmware/uefi/map.rs) retains the original kind,
attributes and descriptor stride. A retained DTB must fit a single Loader
Data descriptor. Each ACPI read must fit a single ACPI Reclaim or ACPI NVS
descriptor. Adjacent descriptors cannot jointly qualify one such read.
Only conventional memory without a runtime obligation enters the
conventional iterator. The allocation owner still checks access and custody. The check uses
bounded pairwise comparisons without ordinary allocation. The selected test
profiles use a limit of 512 descriptors; other images set their own validated
configuration bound.

Use `DeviceTree::Memory(bytes)` when the platform supplies the DTB as a
memory description. The adapter checks the retained copy and runs the same
bounded parser as OpenSBI. A retained memory description can occupy up to
2 MiB including firmware padding. The parser limits the combined structure
and strings blocks to 256 KiB. Use `DeviceTree::Description(bytes)` for a DTB
used only for hardware description. Its reservations still constrain RAM
admission. Pass `None` when the loader has no DTB.
`Boot::device_tree_description` exposes the checked immutable blob. Node
identities and property positions stay scoped to that original description.

`Boot::conventional_ram` is present when both memory descriptions were supplied.
It walks their intersection without allocating, returning whole UEFI pages
that are conventional memory, are outside both kinds of DTB reservation
and have no UEFI runtime obligation. It preserves the UEFI descriptor kind
and attributes. The original DTB and UEFI descriptions remain available
through `Boot`. Initial RAM admission still requires the remaining platform
reservations, active image/stack/translation storage, verified access and old
device isolation.
[UEFI adapter](../metal/src/firmware/uefi/) ·
[Formal boot contract](https://github.com/shuyra-arche/document-limen/blob/c6911e2f09384c9473467472edec2a7e6bfc3692/server/entry/boot/platforms.md)

### x86_64 q35

The major enters Metal through the System V ABI in 64-bit ring 0 with paging
enabled. Metal checks CPL and CR0.PG, switches stacks and installs 256
diagnostic gates using the current code selector. The loader's GDT and page
tables remain active.

Before exiting Boot Services, the loader finds a healthy enabled AP using MP
Services, reserves an executable SIPI page below 1 MiB and uses UEFI Stall
to calibrate a TSC delay. It supplies the page and delay to the xAPIC
INIT/SIPI path. The reset stub expects a four-level identity map and addresses
below 4 GiB for the page-table root, GDT base, entry and launch record. The
minor enters long mode and loads the kernel IDT. The debug ports belong to the
test image.

The loader obtains the ACPI 2.0 RSDP from the UEFI configuration table and
supplies independent read access to the retained ACPI pages. Limen checks
every requested extent against the final ACPI Reclaim or NVS descriptors
before asking for its bytes. The bounded reader validates the RSDP, XSDT and
referenced tables. It preserves raw entries for unsupported bindings and
decodes MADT processor and interrupt-controller descriptions. Boot compares
the major's enabled MADT entry and local controller address with CPUID and
the active xAPIC base. The test also compares the selected minor with MADT
and checks the ACPI exclusions. [x86_64 entry](../metal/x86_64/src/processor/startup.rs)

### AArch64 virt

The test profile uses Cortex-A57, non-secure EL1, GICv3 and a firmware DTB.
The loader finds the DTB in the UEFI configuration table, validates its extent
and copies it into loader-owned pages before exit. It discovers the target CPU,
PL011 address and PSCI conduit from the tree.
[PSCI admission](../metal/src/firmware/psci/mod.rs) verifies the declared
conduit and required version with the selected transport. The admitted
endpoint retains that provider and conduit through subsequent calls.

Metal masks DAIF, selects `SP_EL1`, switches stacks and installs the aligned
EL1 vector table. Admission verifies that the DTB matches its declared extent
and fits in retained loader data in the final map. The platform supplies it
as `DeviceTree::Memory` to enable cross-checking. The minor starts through
PSCI `CPU_ON` with a launch record as context, restores the major's EL1
translation controls and installs its stack and vectors. QEMU verifies the
HVC conduit. [AArch64 entry](../metal/aarch64/src/processor/startup.rs) · [PSCI](../metal/aarch64/src/firmware/psci.rs)

## Processor descriptions

The Device Tree CPU bindings share a private Processor Description scope.
It checks the original /cpus parent, one- or two-cell scalar identities
with zero size cells, direct CPU children, status, bounded enumeration
and duplicate identifiers. Both ISA consumers use the original node
locator; a CPU-looking child without a valid device_type is rejected.
RISC-V keeps its full Hart ID and interrupt-controller phandle resolution;
Arm interprets the MPIDR affinity mask and the PSCI enable method. The
original capacities and public query boundaries are retained. x86 instead
uses its actual ACPI MADT and native CPUID identity; no DTB-shaped x86
placeholder or shared execution authority is introduced.

AArch64 and x86 Processor Description now interpret the actual instruction
features and execution-control fields separately. AArch64's ID_AA64PFR0_EL1
FP/AdvSIMD fields must describe the same supported floating capability;
CPACR_EL1 independently describes access. x86 keeps CPUID instruction
capabilities distinct from CR0/CR4 and the OSXSAVE state report. The
Execution Profile owns one local native observation shared by cooperative
switching and runtime IRQ admission; asynchronous return still checks the
additional NMI or CET, return flags and supervisor-state conditions in
its own runtime path. These pure descriptions do not grant native authority.

Both DTB CPU descriptions retain the original validated scope. `read` rejects
invalid or duplicate CPU identities before exposing any candidate. Later
CPU lookup does not repeat the whole-scope duplicate check. The original
physical CPU identity is separate from a controller's target index;
PLIC, APLIC and ACLINT interpret their interrupt bindings in Interrupt,
using Processor Description only to identify the original CPU node.

The CPU identity value is shared across all three architectures and retains
its actual source type: a DTB node or the original validated MADT table
and processor record. The x86 CPU scope enumerates usable Local APIC and
Local x2APIC declarations, preserving the full ID, UID, enabled and
online-capable facts. Absent placeholders remain in the raw MADT.
Legacy xAPIC membership is only a description fact; live controller
mode, destination range and actual register access remain in Interrupt.

Each ISA description retains the original supplied source and the interpreted
capability set. The RV64 decoder resolves modern and legacy DTB strings;
Arm interprets the original PFR0 fields; x86 interprets the selected CPUID
leaf. All three do this at construction, using their own input encodings.
Capability queries read the same compact known/present representation
without interpreting the original encoding again. An unrecognized field or
an unobserved CPUID leaf is unknown, not a negative observation.
Native consumers retain their own scope and admission conditions. No
descriptor grants register access, proves timing bounds, or establishes
an installed execution profile.

## Interrupt ownership

On RV64 the [supervisor reception lines](../metal/src/interrupt/treaty/reception/supervisor.rs)
belong to the executing Hart. The PLIC borrows the external line and the
timer borrows the timer line. Masking either line leaves the producer's
outstanding work intact.

* **PLIC completion.** The [original context](../metal/riscv64/standard/src/interrupt/external/plic/context.rs)
  records a round before the destructive claim read. An unrecognized source
  keeps the context reserved. A valid claim can be borrowed again without
  reading the device. After servicing the source, completion checks its
  enable bit and issues one write. Observation leaves the claim pending.
  Platform acceptance must match the controller, context, round and source.
  Only the matching pending write on the original line can reopen the context.
* **Supervisor timer.** The [admitted timer](../metal/riscv64/standard/src/interrupt/internal/timer/native.rs)
  checks a deadline against its own Clock before programming. Sstc verifies
  the requested count through the provider selected at admission. SBI TIME
  uses the admitted firmware service and has no comparison readback. If the
  effect is uncertain, confirmation observes the outstanding step without
  repeating a write or switching providers. A failed firmware call cannot
  be confirmed by reading Sstc.
* **Clearing and retry.** The [timer state](../metal/riscv64/standard/src/interrupt/internal/timer/mod.rs)
  retains the predecessor while masking the line, disabling the comparison
  and waiting for the pending indication to drain. Only a clear of a
  previously armed comparison can continue a due interrupt. A retry checks
  its next target before settling the original clear.

AArch64's architectural Generic Timer belongs to
`metal/aarch64/src/interrupt/internal/timer/`. The original GIC remains at
`metal/aarch64/src/interrupt/gic/`, with one physical domain and independent
Distributor, Redistributor and CPU Interface components. SPI routing,
PPI/SGI inputs and the actual claim completion remain with their original
owners. No duplicate GIC domain or external forwarding module is created.

On x86_64 the [local APIC reception slot](../metal/x86_64/src/interrupt/internal/apic/reception.rs)
retains the original vector through EOI. Both the countdown and TSC-deadline
timers check their own eligibility before resuming that slot. A received vector
can issue EOI only while it is the highest in-service vector. After the write,
recovery only observes the original ISR bit until it clears. A later delivery
on the same vector has a new claim round. An earlier observation cannot settle it.
Settling EOI alone does not establish that a timer expired.

## Counter sources

Each backend's `src/chrono/` directory separates the portable description
and frequency interpretation (`description.rs`) from counter admission
and reading (`counter.rs`). The backends retain their own RISC-V time,
Arm virtual counter and x86 TSC qualifications. Each native backend implements the Chrono-scoped
Register treaty with its own associated Description and actual register read.
Description does not implement the hardware operation. RISC-V/Arm retain the
original DT scope; x86 records the real local CPUID facts in TscDescription
and checks the same processor and fresh facts on admission. Clock binds the
operation only after checking the current processor and the native rate.
Both device-tree Chrono descriptions consume the original DeviceTree through
Platform's description Treaty. The RISC-V timebase locates the unique
`/cpus` scope and decodes `timebase-frequency`; Arm locates the enabled
architected timer and decodes its optional `clock-frequency`. Both use the
same checked one-cell decoder. Processor enumeration and interrupt routing
are separate descriptions; the timer admission still checks the actual CPU
and counter source association. HPET already consumes the ACPI Treaty; x86
TSC describes actual local CPUID facts, not a fabricated firmware node.

The common Counter retains the admitted operation and rate, not an arbitrary
caller-supplied safe read function. All native counter owners expose their
original Clock and only the additional real source relationship needed by
their comparators. Raw observation counts come from Sample; an exact native
comparison request belongs to the admitted Clock, not to an ISA-specific
forwarding method. Such a request proves neither expiry nor authorization.
Independent construction of Deadline and decoding a target from another
clock remain unavailable to external consumers. The contract does not prove
cross-processor continuity or worst-case timing. Register reads and mapped
reads are common access forms, independent of the selected ISA. The HPET device protocol lives in
`metal/x86_64/src/chrono/hpet/`, with its original mapping, configuration and effect
ownership. Its admission requires a matching ACPI description and actual
ordered, exclusive device access; compilation on another ISA does not establish
that a platform supplies an HPET or a valid mapping. Native HPET observation
is verified on the existing x86_64 q35 fixture.

## Interrupt and translation profiles

| QEMU platform | Internal interrupt | External interrupt | Internal MMU | External MMU |
| --- | --- | --- | --- | --- |
| RV64 virt | Supervisor timer through SBI TIME or Sstc | PLIC claim/complete and APLIC direct delivery | Sv39, Sv48, Sv57 | RISC-V IOMMU with a one-level device directory and Sv39 first-stage translation |
| x86_64 q35 | xAPIC in-service vector and EOI | I/O APIC delivery from a UART | Four-level IA-32e paging with 4 KiB leaves and qualified large pages | Intel VT-d legacy translation or AMD-Vi with an IVHD-selected requester |
| AArch64 virt | GICv3 CPU interface acknowledge, priority drop and deactivate | GICv3 Distributor SPI from PL011 | EL1 stage 1, 48-bit VA and 4 KiB granule | SMMUv3 stage 2, linear stream table and 4 KiB granule |

The x86 and Arm guests switch the active CPU root, exercise an alias and
restore the firmware root. On all three architectures a PCI EDU function
issues writes at a nonidentity IOVA. The RISC-V IOMMU, VT-d and SMMUv3
guests revoke write permission, invalidate the old translation and repeat
the write to the same address. The AMD-Vi guest removes the device binding
and repeats the write after its matching completion store. The RV64 guest
also checks the controller's debug translation interface and completion
across command queue wrap.

Metal MMU owns the table tree, and the dedicated Cell adapter supplies the
original accepted page and its exact return. The Internal MMU backend owns
native format, descriptor, installation and synchronization effects. Observing
a new root confirms local installation. Retirement requires the original
withdrawal and completion evidence before returning its accepted material.

These tests exercise individual controller and translation backends.
Delivery to a waiting Unit, system-wide retirement of mappings and physical
boards require separate integration and verification.

### Translated requester group on RV64 virt

The four-hart `owned-root` guest inventories the GPEX host and two EDU
functions, 00:06.0 and 00:07.0. The Nest retains two original PCI stop
controls, two independently observable one-command DMA engines and two
RISC-V directory entries for one Sv39 root and PSCID. The group can issue
one read per member concurrently on the same granted range. A write goes
to one selected member. A submitted epoch closes to new commands.

The source worker discovers the old binding after the caller releases its
holding. It stops each member after its own drain and withdraws both native
entries before returning the root. The test withholds one drain witness,
checks that the other member settles independently, and reads each EDU's
saved data back through a later binding. QEMU completes its synchronous
PCI transaction before clearing the EDU RUN bit. Endpoint caches, posted
fabric and physical boards need their own drain evidence.

### Fixed DMA protection on the RV64 virt PCI bus

QEMU 11.1.3 `virt,iommu-sys=on` exposes one system RISC-V IOMMU to
the OpenSBI Supervisor guest. Its DDTP Off/Bare selector controls the
whole routed GPEX bus with one hardware gate. Bare forwards incoming
bus addresses directly. Off faults PCI memory requests from the group.
There is one configuration and no address comparator, overlapping region
priority or per-member mode. The guest checks all root-bus functions and
the device-tree input routes. The pinned board supplies only the GPEX
host and two exclusive EDU devices at 00:06.0 and 00:07.0.

Before selecting Bare, the owner takes the original registers, bounded
command drivers and coherent RAM for every possible EDU transfer. The
trusted drivers can issue only their authorized four-byte commands.
The fixture excludes hotplug, reset, ATS, peer traffic and other issuers.
The host's fw_cfg DMA port and the IOMMU's own queue writes lie outside
this gate. The guest leaves fw_cfg unused and all IOMMU queues inactive
during both Bare epochs. This qualification covers the named PCI group.

Closing stops new commands, drains both original EDU engines, disables
both PCI bus masters and reads back the original complete Off word before
returning either grant. A resident slot retains the group when its business
caller returns. A second entry drives the original stop and observes its
completion, including one deliberately withheld submission acknowledgement.
The verification guest performs distinct reads
and writes with both functions, holds one completion while the other
settles, and checks neighboring RAM. A separately owned fault queue
captures each original device ID, attempted address and disabled-DMA
write fault in Off. The guest restores the queue's original configuration.

CPU fixed projections on RV64 OpenSBI have no guest-owned PMP entries.
Firmware reports a four-byte PMP granule. Two different one-byte views
within that granule retain separate rights and retirement receipts.
A local change that would require an independently programmable boundary
is rejected. The AAVMF EL1 and OVMF profiles use their qualified
translation facilities and have no independent fixed-region protection
owner registered here.

## Early physical exclusions

RV64 supplies the resident image extent from its linker. The UEFI loader
supplies the physical image extent under the entry identity map. The test
loaders take it from UEFI Loaded Image before ExitBootServices. Common boot
checks that the image contains the major and early trap stacks before
delivering the handoff.

`Boot::exclusions` records the resident image, both kernel stacks, the
retained DTB and UEFI map bytes, and the original firmware reservations.
It walks the existing bounded descriptions without allocating a second range
table. Separate claims can overlap. An overlap with a live byte range retains
the queried physical range, including a whole page that contains only some
of those bytes. Image-owned minor stacks remain covered by the image.

`Exclusions::retains` keeps ranges reserved unless retirement evidence covers
the whole query. The permanent stack must be active, the relevant readers
and processors must have left the old storage, and the owners must confirm old
CPU translations and page-table walks have retired and old device access
is isolated. The current boot backends provide no such combined evidence.
The image, kernel boot stacks, retained handoff bytes and non-reclaimable
firmware reservations remain excluded while this handoff owns them.
DTB reservation attributes stay available, including `reusable`. A device
pool described by a DTB keeps its reservation until its owner can hand it off.
ACPI reclaimable memory stays reserved until ACPI has been enabled.
Reclaimable firmware claims become eligible for later admission when all
their conditions hold. The caller still establishes RAM provenance,
granularity and actual access before handing a range to Allocator.

## Organizing early physical regions

`Boot::regions` writes a sorted table into fixed, caller-supplied storage.
It uses DTB RAM on OpenSBI, conventional UEFI memory when only that memory
description is supplied, and their checked intersection when both are
available. The table clips each input to the completed retirement scope,
excludes granules touched by fixed claims and preserves the source and
attributes in each `allocator::RegionDescription`. Invalid geometry or
insufficient table space clears the output.

To reserve a local root, its owner supplies an exclusive `MappedRange` whose
writable byte slice corresponds to the indicated physical range. An existing
Bump cursor reserves the requested Rust `Layout` within that mapping. The
handoff verifies both address alignments, subtracts all granules touched by
the reservation and returns the exact uninitialized root bytes and their
physical provenance as `allocator::RootStorage`. A failed request leaves the
mapping and region table with their owner. `Regions::allocator` checks the
complete initial layout and receivers before consuming that storage. In the
target fixtures, a boot without retirement and mapping evidence delivers no
usable RAM or root. Foundation scenarios also exercise admission with a
bounded RAM grant and its validated mapping.
