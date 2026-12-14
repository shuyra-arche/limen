# Memory, Description, Firmware and Boot interface ownership

This is a bounded inventory of common Metal exports and reachable members at
[`8576b512`](https://github.com/shuyra-arche/limen/tree/8576b512222f54c6ca37c1b21f3bd69a78d75430),
tree `8bf95706297931ba49ff9becaffa6ba1a48124b0`. It combines a mechanical
definition inventory with reviewed ownership families and bounded source
witnesses. It does not establish every receiver call or downstream consumer,
and it does not propose deleting an export.

The [definition index](memory-domains.tsv) contains **2,188 unique definitions
and members**, including 838 locally derived implementation rows. The
[manifest](memory-domains.json) contains the input hashes, target presence,
30 ownership families, 324 defining-item alias groups, 174 public reexport
edges, and the selected source witnesses. Expanded aliases do not create a
second copy of each member in the index.

## Scope and enumeration

The input consists of four already generated rustdoc JSON views of the common
`metal` crate. Their format version is 61 and `includes_private` is false;
doc-hidden public items present in those inputs are retained. The inventory
reuses those compiler outputs without a new kernel build. The independent
audit tool is built separately on Host. Input hashes in the manifest identify the
exact compiler output used; target presence means presence in those views,
not every possible feature or custom `cfg` combination.

| Definition source | Unique rows across the four views |
| --- | ---: |
| `metal/src/boot/` | 35 |
| `metal/src/description/` | 377 |
| `metal/src/firmware/` | 268 |
| `metal/src/memory/` | 1,508 |
| **Total** | **2,188** |

| Target code | Compiler view | Rows in that view |
| --- | --- | ---: |
| H | `x86_64-unknown-linux-gnu` | 2,075 |
| R | `riscv64gc-unknown-none-elf` | 2,135 |
| A | `aarch64-unknown-uefi` | 2,144 |
| X | `x86_64-unknown-uefi` | 2,116 |

These are definition/member counts, not independent capabilities or caller
counts. The union includes 951 function rows, 574 local trait-implementation
rows, 206 field rows, 138 variants, 122 structs, 64 modules, 41 enums, 33
associated types, 24 traits, 12 constants, 12 aliases, seven macros and four
associated constants. Of the function rows, 288 are locally derived; 550
implementation rows are derived. Inherent impl containers are not separate
API rows, but their public members are included.

The [shared extractor](../../tools/metal-audit/src/extract.rs) starts at public module paths,
follows public reexports, and includes public inherent methods, trait items,
public fields, enum variants and their fields. It also records local explicit
trait implementations, including default-visibility implementation members
and generic or primitive implementations such as `TableFormat for F` and
`Width for u8`. Inherited standard-library synthetic/blanket implementations
are counted separately by the shared extraction and are not copied into this
index. Locally derived relationships remain visible and are marked `derived`.

Types reachable through signatures are included even when their definition
has no externally nameable path. Five such definitions occur here:
`source::sealed::Sealed`, External `PreparedPage`, Internal `BorrowedBranch`,
Internal `Protection`, and `register::sealed::Width`. Their index
`public_path_count` is zero. A sealed bound is not an invitation for an
external Provider to implement it.

Each row has a source-based ID shared with the other domain inventories.
Methods remain attached to their canonical owner even when the impl is
written in a treaty file. A type alias forwards discoverable member paths to
the underlying definition; the relevant generic bounds still determine
whether a particular operation is available. Public reexports crossing into
Processor or Model appear as edges here; their definitions belong to those
domains' indices.

## Evidence levels and current closure

The [reference scanner](../../tools/metal-audit/src/references.rs) reads tracked Rust sources. It expands
nested `use` trees and lexical aliases, records qualified paths, and recognizes
explicit trait implementations and their immediate associated items. It
does not classify arbitrary `.method()` or `.field` tokens by their spelling.
Imports, type positions and value paths are dependencies, not execution
proof. An explicit trait implementation proves provision of that contract,
not that every method executed.

| Index class | Meaning | Rows |
| --- | --- | ---: |
| P | Direct syntactic reference or implementation in Server, Backend or Platform | 392 |
| T | Direct reference in tests, benches, verification Images or independent Guests, with no P role resolved | 121 |
| C | Direct reference observed only within common Metal | 78 |
| N | Namespace-prefix navigation only; all these rows are modules | 39 |
| U | No reference resolved by this scan | 1,558 |

T can coexist with common-Metal references. U contains all 838 derived rows
and 720 explicit rows. **U is unresolved, not unused**: operators, derived
traits, inferred receivers, generic dispatch, field projections, macro
expansion and external crates can use a member without a resolvable qualified
path in this scanner. The external-caller inventory remains open for every
proposed visibility change.

Source role is determined by location, separately from interface role:
`S` Server, `B` Backend, `P` Platform, `I` verification Image, `G` independent
Guest, `T` test, `b` bench and `M` common Metal. No direct Platform reference
was resolved in these four domains. That observation does not establish that
Platform cannot consume these interfaces through aliases, wrappers or an
Image-selected Provider.

The TSV contains the total direct-reference and namespace-reference counts
for each definition. It links to at most one strongest source witness per
observed role, plus the typed witnesses registered in the frozen manifest;
it is not a dump of all reference locations. A `-` in `witness_indices` means
no resolved witness.
The manifest contains 1,088 deduplicated witness
locations. Its evidence kinds distinguish qualified paths, imports,
reexports, trait implementations, trait-member implementations, namespace
prefixes and manual typed traces.

The frozen manifest records fourteen receiver/field witnesses checked by
following the actual typed binding, rather than matching a leaf name:

| Definition / operation | Exact source relationship |
| --- | --- |
| `MappedRange::{split,publish_image,bytes}` | In [publication contracts](../../metal/tests/memory/access/publication.rs), `mapping` is the result of `MappedRange::new`; `code` is the second result of its split. |
| `RegisterRange::{restrict,supports}` | In [device contracts](../../metal/tests/memory/access/device.rs), `parent` is constructed as `RegisterRange`, and `child` is returned by its restriction. |
| `layout::Path::{indices,base}` | In [Server boot tree construction](../../server/src/entry/boot/tree.rs), the imported `Path::new` result is the unshadowed receiver for both calls. |
| Seven `uefi::Loader` fields | In [UEFI description admission](../../metal/src/boot/handoff/uefi.rs), the parameter is explicitly `&Loader`; `descriptors`, `stride`, `version`, `descriptor_limit`, `device_tree`, `acpi` and `image` are projected from that parameter. |

The manifest retains the supporting source lines and explanation for each
of these traces. They are witnesses for those exact members, not a claim that
every method or field in the same family has a resolved caller.

### Additional device-barrier witness

A later source review confirms a common-Metal consumer for canonical record
`18b4e70a60b3de5c`,
`metal::memory::register::DeviceBarrierOperation::synchronize`.
The generated `8576b512` row remains `U`, with zero resolved references and
`-` as its witness index.

In the [pinned caller](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/memory/access/treaty/register.rs#L8),
the hidden reexport names the original
[DeviceBarrierOperation type](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/memory/register.rs#L16).
`synchronize_device` explicitly declares
`LIMEN_DEVICE_BARRIER: DeviceBarrierOperation` and then calls
`LIMEN_DEVICE_BARRIER.synchronize()`. The declared receiver type identifies
the exact method; this is not a match on the word `synchronize`.

This supplementary source witness is outside the fourteen typed witnesses
stored in the frozen manifest and does not change its counts or generated
classification. It establishes this specific source-call relationship,
without establishing execution, hardware ordering or completion, other
receiver targets, or closure of downstream consumers.

### Additional Cache publication witnesses

The following source review uses
[`e78a1715`](https://github.com/shuyra-arche/limen/tree/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3).
It supplements the frozen snapshot without changing its JSON, TSV,
classifications or registered witness totals.

- [MappedRange::publish_image](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/metal/src/memory/access/treaty/ram.rs#L263)
  declares the exact writer function-pointer type and invokes it with the
  original virtual extent. Server's
  [image-storage initializer](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/server/src/utils/allocator/allocation/storage.rs#L59)
  calls this consumer after initializing its retained mapping.
- AArch64's [Cache provider](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/metal/aarch64/src/cache.rs#L8)
  implements `Publication`; the
  [Platform alias](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/metal/platform/src/qemu/aarch64/mod.rs#L3)
  reaches the [full Image binding](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/verify/image/guest/entry.rs#L130).
  The macro chooses the blanket `InstructionPublication::publish` method,
  canonical record `5c1caa43d7583487`, which calls that provider's
  `instructions`. This resolves this concrete generic chain, not every
  generic instantiation.
- The [SMMU format](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/metal/aarch64/src/mmu/smmu/table.rs#L50)
  explicitly calls `<crate::cache::Cache as Publication>::device`.
  Record `a41b241553faba08` has a registered provider-definition witness
  (`350`); this later source call is distinct evidence. The selected
  operation is native to that format, not read from the Image's full table.
  [Startup::clean_launch](https://github.com/shuyra-arche/limen/blob/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3/metal/aarch64/src/processor/startup.rs#L42)
  likewise directly calls native `clean_to_coherency`.

At this reviewed source, `LIMEN_CACHE_PUBLICATION` is emitted but has no
observed repository read declaration or production call. This is not a
downstream absence proof. The later [full-binding contract](../../metal/tests/cache.rs)
explicitly reads the table in its own Host executable and tests both slots;
the [writer-only contract](../../metal/tests/memory/access/publication.rs)
retains its separate link boundary. These are test consumers, not new
production routes. `PublicationSet::instructions` (`4d8b7579345b0ce3`) and
`PublicationSet::device` (`bed7a3400ceae6ae`) retain their frozen `U` rows.
None of these source or Host findings proves actual device visibility,
instruction fetch, remote coverage or hardware completion.

### Additional requester-command witnesses

The following typed-source review uses
[`9b209dec`](https://github.com/shuyra-arche/limen/tree/9b209dec07eecf337698455384e22f598c228721).
It supplements the frozen snapshot without changing its JSON, TSV, owner
rules, classifications or registered witness totals.

| Canonical record | Exact source relationship |
| --- | --- |
| `26f7a35c3613dcdf`, `BindingControl::pending_change` | [VT-d retirement](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/x86_64/src/mmu/vtd/binding.rs#L234-L267) calls the trait's default recovery method from its explicit `BindingControl` implementation when the original retirement remains unconfirmed. |
| `69a742a9a057ba21`, `BindingCommand::command` | [External Usage](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/external/usage/binding.rs#L79-L85) projects the original command from `State::Publishing` and `State::Withdrawing`; [both variants](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/external/usage/binding.rs#L24-L29) explicitly contain `BindingCommand<B, R, I>`. |
| `a08d1bb97a2cb7a7`, `BindingCommand::effect`, and `ba59438681515108`, `BindingEffect::binding` | [The same Usage](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/external/usage/binding.rs#L73-L77) derives its binding from that typed command. The [default recovery method](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/binding.rs#L54-L57) uses the same projections to recover only the exact binding. |
| `065bcfb8a418acb4`, `BindingCommand::observe` | [VT-d observation](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/x86_64/src/mmu/vtd/binding.rs#L275-L284) receives `BindingChange<Self>`, the [alias](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/binding.rs#L63-L67) for the canonical command type, and calls its observation method against the controller's retained command. The [AArch64](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/aarch64/src/mmu/requester.rs#L59-L68), [RV64](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/riscv64/standard/src/mmu/requester.rs#L59-L68) and [AMD-Vi](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/x86_64/src/mmu/amdvi/binding.rs#L222-L232) adapters expose the same explicit receiver relationship. |

Recovery does not publish a replacement command.
[`BindingCommand::observe`](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/binding.rs#L101-L124)
rejects a nonmatching command before invoking native advancement.
[External Usage](https://github.com/shuyra-arche/limen/blob/9b209dec07eecf337698455384e22f598c228721/metal/src/memory/mmu/external/usage/binding.rs#L88-L141)
retains the original frozen root and pending change after an inconclusive
observation or unconfirmed withdrawal; only confirmed withdrawal permits
returning that root. Native completion, traffic drain and backing-retention
obligations stay with their original owners.

All five generated records remain `U` in the historical reference pass.
These are supplementary source-call witnesses, not new execution results,
a complete typed call graph or closure of downstream callers.

## Ownership families and actual boundaries

Every enumerated row belongs to one reviewed family below. This is a
responsibility classification, not a proof of individual dynamic call
closure. The manifest holds the same family keys and a more detailed
responsibility statement. Navigation-only definitions account for two
Description, two Firmware and three Memory rows.

### Boot, descriptions and firmware

| Family key | Rows | Interface roles and owner | Representative source witness |
| --- | ---: | --- | --- |
| `boot` | 35 | Consumer/assembly; original Major, retained firmware descriptions and Image resident material | [Server direct boot](../../server/src/entry/boot/direct.rs) uses `boot::treaty::write`; [Major admission](../../server/src/entry/boot/major.rs) takes `Admission`. |
| `acpi` | 220 | Consumer; validated slices retain the original ACPI table bytes | [x86 I/O APIC routing](../../metal/x86_64/src/interrupt/external/ioapic/route.rs) consumes the described polarity and trigger values. |
| `dtb` | 155 | Consumer; original DTB bytes, nodes, ranges and checked bindings | [AArch64 counter admission](../../metal/aarch64/src/chrono/counter.rs) uses Device Tree descriptions and their errors. |
| `sbi` | 119 | Consumer/provider/assembly; original endpoint and separately admitted services | [RV64 SBI Backend](../../metal/riscv64/standard/src/firmware/sbi.rs) provides transport; [Server handoff](../../server/src/entry/boot/handoff.rs) retains `SbiServices`. |
| `psci` | 80 | Consumer/provider; actual conduit and checked PSCI service | [AArch64 PSCI Backend](../../metal/aarch64/src/firmware/psci.rs) handles firmware return values and required version. |
| `uefi` | 49 | Consumer/assembly; Loader buffers, image and read access; checked map observation | [UEFI Image](../../verify/image/guest/uefi/lib.rs) constructs handoff data; the typed Loader projections above are common-Metal consumers. |
| `firmware-map` | 18 | Consumer; actual firmware map and reader | [Server physical-memory admission](../../server/src/entry/boot/physical.rs) distinguishes `MemoryUse` values. |

Descriptions do not confer access rights or controller authority. ACPI and
Device Tree parsing retain their original bytes; subsequent admission must
corroborate the actual device. `Loader`'s public fields carry trusted input
but do not replace the range, lifetime and source checks in `describe`.
Firmware region classification does not allocate or reclaim that region.

Boot has a real mixed role: `Admission` is consumed by Server, while
`MajorMaterial` reexports and `limen_riscv_major!` support Image construction.
The audit records those roles without mechanically renaming the treaty or
moving every exported type into a separate wrapper module. Doc-hidden public
helpers, including `riscv_arrive` and the reexported startup/terminal operation
sets, remain part of the recorded compatibility surface.

### RAM, device access and publication

| Family key | Rows | Interface roles and owner | Representative source witness |
| --- | ---: | --- | --- |
| `ram` | 51 | Consumer; original mapping and exclusive/retained borrow | [Server argument preparation](../../server/src/units/arguments.rs) constructs `MappedRange`; publication contracts exercise the typed split/write relationship. |
| `register` | 75 | Consumer/provider/assembly; original device mapping and effect owner | [AArch64 device ordering](../../metal/aarch64/src/device.rs) implements `DeviceBarrier`; [device contracts](../../metal/tests/memory/access/device.rs) exercise bounded ranges. |
| `publication` | 12 | Provider/assembly; Image-selected RAM-domain Provider and actual writer | [AArch64 cache Backend](../../metal/aarch64/src/cache.rs) implements publication. |
| `access-assembly` | 3 | Assembly; final Image selects two publication Providers | [Image entry](../../verify/image/guest/entry.rs) uses both `access::assembly` macros. |
| `command` | 18 | Consumer/provider; actual controller and original command | [Server external command handling](../../server/src/cross/custody/external/command.rs) consumes command direction and retained controller relations. |

`RegisterRange` proves window geometry, while `RegisterMapping` and its
borrowed windows retain the mapping. Ordering does not acknowledge a
controller command or drain DMA. `PublicationSet` binds operations; it is
not completion evidence and does not satisfy a different processor's local
fetch obligations. These duties stay with the original writer, executing
processor and device-effect owner.

At the recorded snapshot, one assembly export had a treaty source location:
[`limen_device_barrier!`](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/memory/access/treaty/register.rs#L37).
It emitted the final Image's selected barrier static and used the doc-hidden
`DeviceBarrierOperation` reexport. The inventory records that source location
and assembly role. The root macro path and helper path remain compatibility
obligations for a later relocation; that relocation does not change these
recorded family counts.

### Translation and table material

| Family key | Rows | Interface roles and owner | Representative source witness |
| --- | ---: | --- | --- |
| `mmu-assembly` | 4 | Assembly; final Image selects three translation Providers | [Image entry](../../verify/image/guest/entry.rs) invokes the architecture translation macros. |
| `mmu-native` | 93 | Provider/assembly; original Processor controls and selected Backend | [AArch64 registers](../../metal/aarch64/src/mmu/registers/mod.rs) implements `Maintenance`. |
| `mmu-format` | 81 | Consumer/provider; original table node, format and actual material Provider | [Server CellPage](../../server/src/basis/cell/table/mod.rs) implements `TableMaterial`. |
| `mmu-descriptor` | 18 | Consumer/provider; original 4 KiB table and protected descriptor | [Server continuation buffer](../../server/src/cross/continuation/buffer.rs) depends on the page-size constant; implementation retains aligned descriptor rules. |
| `mmu-device` | 47 | Provider; original I/O format and controller binding | [Server external custody](../../server/src/cross/custody/external/custody.rs) constrains its controller with `TreeBinding`. |
| `mmu-binding` | 83 | Consumer/provider; original controller command and outstanding effects | [AArch64 requester](../../metal/aarch64/src/mmu/requester.rs) implements `BindingControl`. |
| `mmu-external` | 173 | Consumer/provider; original requester, controller, tree and usage relation | [Server Nest error translation](../../server/src/basis/nest/error.rs) preserves distinct external failure cases; custody retains the actual relation. |
| `mmu-layout` | 196 | Consumer; Server builder and original layout material | [Server boot layout](../../server/src/entry/boot/layout.rs) constructs `Plan`; boot tree construction consumes `Pages` and `Path`. |
| `mmu-internal-control` | 23 | Provider/assembly; executing Processor, installation domain and its Provider | [AArch64 installation](../../metal/aarch64/src/mmu/installation.rs) implements `LocalTranslation`. |
| `mmu-internal-format` | 67 | Consumer/provider; actual `InternalFormat` profile and encoder | [AArch64 format binding](../../metal/aarch64/src/mmu/format.rs) supplies `CpuFormat` and encoding; Server consumes the bound format. |
| `mmu-internal-isa` | 222 | Consumer/provider; actual target controls, admission data and format | [AArch64 format description](../../metal/aarch64/src/mmu/description.rs) consumes target root/profile values. |
| `mmu-internal-runtime` | 193 | Consumer; original local context, tree nodes, uses and retirement | [Server Nest error translation](../../server/src/basis/nest/error.rs) handles `LocalTableError`; the owning mechanisms retain outstanding work. |
| `mmu-tree` | 79 | Consumer/provider; original `TableStore`, root/branch and material Provider | [Server table construction](../../server/src/basis/cell/table/construction.rs) consumes `TableStore`. |
| `mmu-sv` | 9 | Consumer/provider; checked physical address and encoded page number | [RV64 format encoding](../../metal/riscv64/standard/src/mmu/format.rs) constructs `PageNumber`. |
| `mmu-treaty` | 58 | Consumer exports; original translation and material owners | [Server recovery](../../server/src/basis/nest/recovery/mod.rs) consumes privilege and translation contracts. |

Three boundaries materially constrain a later visibility refactor:

1. **Provider is a role, not an ISA directory.** Server's `CellPage` supplies
   the unsafe `TableMaterial` contract, including the original allocation,
   preparation, turn, access, retirement and receipt relations. Moving all
   Provider interfaces behind architecture-only modules would break a real
   Server provision path.
2. **`mmu::internal` has public consumers.** Server boot directly builds
   layouts and CPU trees with `InternalFormat`, `Plan`, `Pages`, `Path` and
   table material. The module name is not evidence that these interfaces
   can be hidden. `InstallationSet` is a static Provider binding, whereas
   runtime `LocalContext`, usage and retirement retain their original
   ownership and pending obligations.
3. **Geometry budgets belong to the mechanism that states them.** The
   [descriptor mechanism](../../metal/src/memory/mmu/descriptor.rs) uses 4 KiB,
   512 little-endian 64-bit entries. The current
   [Internal format](../../metal/src/memory/mmu/internal/format.rs) has at
   most five levels. The [device Format](../../metal/src/memory/mmu/device.rs)
   instead admits one to three levels, each with at most 512 reachable
   entries. The common `TableFormat` contract describes per-level geometry;
   this inventory neither generalizes InternalFormat nor assigns its budget
   to all translation formats.

Runtime `BindingControl` remains a controller protocol; the word "binding"
does not make it Image assembly. Aliases such as `OwnedTable` share the
underlying table mechanism rather than creating another material owner.
Error values, copied observations and static function tables do not establish
completion of the original operation.

## Reproduction and remaining work

Follow the [shared Rust-tool commands](README.md#reproduction), using the four
input files identified by the manifest and the clean pinned source checkout
as `SOURCE_ROOT`. Compiler JSON and the full reference output belong outside
the repository. The tool records the source checkout's HEAD and tree; its
manual ownership and typed-witness rules require that exact reviewed revision.
The shared extraction can regenerate every
expanded public path; the compact committed index groups those paths by
canonical item instead of repeating them for each associated member.

The checked coverage claim is that every extractor row with a definition
source in these four domains appears once in the TSV, all alias/reexport
groups are retained, and all selected witness locations point to existing
source. Zero unresolved rustdoc IDs means the traversed input references
were resolved; it does not prove an exhaustive Rust name resolver or complete
downstream call closure.

Before changing a particular API, close its remaining receiver and field
uses, trait dispatch, construction and recovery paths, macro expansion and
external consumer obligations. For members marked U, first resolve those
uses rather than assuming removal is safe. Tests, benches and independent
Guests must be checked separately from Provider and Server paths. This
inventory records the evidence available now and preserves those open
questions without changing an API, Server policy, algorithm or dependency.

## Requester recovery and DMA ownership

The [typed collector](../../tools/metal-audit/README.md#compiler-resolved-expression-witnesses)
supplements the frozen reference pass. The entries below identify the receiver
or field owner even when a call goes through a re-export. No public path or
signature moves in this change.

| Receiver or field | Caller and responsibility |
| --- | --- |
| `Root::begin_native`, `Usage::{tree_id,binding,phase,observe_native,withdraw_native,into_withdrawn_tree}` | [Typed owner](../../metal/src/memory/mmu/external/usage/controller/typed.rs) keeps the frozen root on admission, recovers its exact command and returns the tree only from Withdrawn. |
| `BindingControl::{begin_binding,begin_retirement,observe_change}` | [Primary](../../metal/src/memory/mmu/external/usage/binding.rs) and [peer](../../metal/src/memory/mmu/external/usage/controller/peer.rs) store an admitted command before reporting its uncertainty. Confirmation must match the original effect. An idle peer has no retained binding. Missing diagnostic detail alone cannot establish idleness. |
| `RequesterPeer::{function,driver}`, `Peer::{new,function,input,binding,pending,retained,into_control}` | [Server group](../../server/src/cross/custody/external/group.rs) checks both firmware routes and observes both claims. Metal holds the peer driver and ECAM function through stop and return. |
| `Peer::{ready,supports,stopped,claim,cancel_unissued,issue_claimed}` | [Command admission](../../server/src/cross/custody/external/command.rs) reserves the selected drains under the original Turn. Only a peer that has not reached enable may cancel its claim after primary failure. |
| `CommandControl::{submit,drained}`, `Peer::drain`, `EcamBusMaster::{enabled,stop}` | [Requester advancement](../../server/src/cross/custody/external/link.rs) retains the primary claim across repeated close, uncertain issue and failed stop. Both independent drain checks precede native withdrawal. [Projection removal](../../server/src/cross/custody/external/view.rs) and [tree retirement](../../server/src/cross/custody/external/retirement.rs) still require their own conditions. |

The [UEFI transfer fixture](../../server/tests/metal/memory/mmu/external_context.rs)
withholds endpoint acknowledgement after EDU completion. It checks that the
same association, root, mapping, exclusion, driver and allowance stay held.
It loses one write acknowledgement after issue and counts actual submissions.
The [supplied SMMUv3 provider](../../server/tests/metal/memory/mmu/aarch64/external/smmu/provided.rs)
also loses the first withdrawal acknowledgement and checks the next observation
against the retained command. RV64 uses its existing two-member
[EDU controls](../../server/tests/metal/memory/mmu/riscv64/internal/owned/device.rs).
The fixtures exclude autonomous access, ATS and unmodelled fabric traffic.
