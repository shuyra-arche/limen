# Limen implementation guide

| Topic | What it covers |
| --- | --- |
| [CPU boot](boot.md) | Major admission, minor launch records, readiness and retry |
| [Platform contracts](platforms.md) | What the OpenSBI and UEFI images supply and what each backend establishes |
| [Metal interface audit](metal-audit/README.md) | Public definitions, members, responsibility owners and bounded caller evidence |
| [Early exceptions](exceptions.md) | Emergency stack ownership, saved CPU state and failure shutdown |
| [Server transitions](transitions.md) | Call capture, replay, IRQ close, projection edits and their owners |
| [Kernel Unit execution](execution.md) | Independent Unit, Room and dispatcher supply, handoff and settlement |
| [Flat and Cell maintenance](memory-maintenance.md) | Logical consent, physical access, bounded Copy and DELETE recovery |
| [Flat and Nest relationship review](relations/README.md) | Declaration decisions, owner checks, Rust migration and measured costs |
| [Verification](../server/tests/README.md) | Host checks, QEMU guests and their expected observations |
| [Source history](history.md) | Upstream checkpoints and notices |

[Metal](../metal/src/) owns the machine model, bounded descriptions, access,
translation trees, processor and timing contracts. The three backends own
native register operations, frame restoration, descriptor encoding and device
controllers. [Platform](../metal/platform/) selects the machine wiring and
firmware conditions. [Server](../server/src/) owns synchronization, allocation,
identity and resource custody. Its CellPage implementation supplies the original
table material and Turn protection to Metal.
See the [formal Metal organization](https://github.com/shuyra-arche/document-limen/blob/f3643fe0bb471f3b0e5947ed67ab5d92f7a33464/metal/README.md).

Basis retains each original owner. Cross joins the owners needed for execution,
Cage delivery and Flat maintenance. The Unit retains the original Nest and Cage
binding. Room retains admission, participation and its Fund ledger. Metal
retains the local comparator loan, running meter and machine departure receipts.
The ordinary Host library compiles the same Unit, Room, wait and recovery
operations. The image selects the provider that can issue a receipt. On Host,
neither a local MMU control nor a resident machine continuation can be
constructed. A caller that needs local processor protection receives the
corresponding acquisition error.

Flat holds maintenance consent, content decisions and operation receivers.
It checks the exact maintenance grant or recovery role in the same Turn as
the Cell transition. Cell retains the physical round, current control identity,
drain and access registration. A completed Mapping settles its original Cell
access and any persistent Pend registration in the retirement commit.

The [common table](../metal/src/memory/mmu/table/) retains the real root
and its original page material. Each CPU tree carries the descriptor operations
for its admitted profile. Usage retains the installation and settlement state.
An inherited branch keeps its original owner. Device directories and command
queues stay with the [RISC-V IOMMU](../metal/riscv64/standard/src/mmu/iommu/),
[Arm SMMU](../metal/aarch64/src/mmu/smmu/), [VT-d](../metal/x86_64/src/mmu/vtd/)
or [AMD-Vi](../metal/x86_64/src/mmu/amdvi/) controller.

Module reads bounded ELF64 `ET_DYN` program headers and a source-scoped
`PT_NOTE` declaration to select a unique exact interface name, ABI and
version supplied by the consumer. Preparation copies and
zeroes private mapped storage and applies the target's relative relocations.
The returned layout gives numeric addresses and requested page permissions.
The initial mapping owner establishes actual permissions and instruction
visibility, then publishes into fixed boot slots. A published module owns
its backing and the uses of already published providers. Each consumer
keeps an exact ModuleUse through its calls and cleanup. Shut closes new uses.
The mapping owner settles old mapping and instruction effects before
reclaim returns the original backing. Metal defines MmuGeometry v1. The RV64 backend
binds an exact RV64 Sv39, Sv48 or Sv57 root contract to the geometry
provider retained by its module. The shared RV64 mechanism checks canonical
addresses, level geometry, physical alignment and the encoder's branch,
leaf and SATP results. The mapping owner supplies the tables. Each hart
checks the installed ASID-zero context and synchronizes its own translations.
The firmware's per-hart maximum limits candidate modes. See the [formal Module contract](https://github.com/shuyra-arche/document-limen/blob/c6911e2f09384c9473467472edec2a7e6bfc3692/server/metal/module/README.md).

Common physical, Internal, External and relative byte coordinates and their
checked geometry are defined directly in Treaty Model. A byte coordinate's
kind carries no runtime space identity or access authority. Firmware bus and
module image coordinates remain local to their owners; installed module
placements and MMU inputs use the corresponding common coordinate kinds.
See the [coordinate contract](https://github.com/shuyra-arche/document-limen/blob/e880dd329171d4631dcfbb3e4da917c4a057a0b1/treaty/model/address.md).

For build commands see the [repository README](../README.md). The architecture
and Treaty contracts are maintained in [Document Limen](https://github.com/shuyra-arche/document-limen).
