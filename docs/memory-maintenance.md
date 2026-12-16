# Flat and Cell maintenance

Flat gives a Cell disposition a sparse logical position. Its Holding identifies
that position and retains any active maintenance request and operation receiver.
Cell owns the original physical instance, admission gate, drain and access
register. Nest owns the Mapping's address range and a directory of independently
identified Projections into Contexts. Each Projection owns its committed
revision and accepted access, any pending replacement and continuous grant
registration. The Context's typed custody owns the native translation effects;
logical removal completes only after those effects and the original accesses
settle. Metal Allocator owns physical allocation, conversion and refund.

These are cooperating owners with different lifetimes. Flat can finish logical
retirement while the original Cell return owner continues physical refund. An
operation's terminal receipt can survive both its Holdings and Cells. Neither
condition implies that physical custody or retained history has disappeared.

The logical contract is defined in Document Limen's
[Context and Projection model](https://github.com/shuyra-arche/document-limen/blob/9e0e662c0d3905a30d929b884de3ee4914a87d26/server/basis/nest/context-projection.md).
This guide describes the implementation's ownership and transition boundaries.

## Flat modules

- `flat/mod.rs` owns the Flat identity and the resident Flat. Its original
  Turn protects the sparse `holding/index.rs` and the DELETE cursor.
- `flat/holding/` owns the Holding record and identity and ordinary Hold,
  Transfer, Select and Release. `index.rs`
  owns prepaid nodes, scoped identities, ordered intervals and replacement
  capacity. `reference.rs` finds the original Holding and plans its joint
  Flat and Cell Turn. `request.rs` owns ordinary Holding requests and results.
- `flat/authority.rs` resolves real Pend grants against the original Flat and
  logical range. The operation checks the current disposition and admission.
- `flat/maintenance/` owns the Holding's maintenance binding, admission and
  exit. `control.rs` and
  `request.rs` retain control, consent and request history. `receiver.rs`
  implements the shared operation lifetime, exact receipt and recovery.
  `zero.rs` and `copy.rs` own their respective byte operations and entry points.
  `resident.rs` handles maintenance rounds for Recoverable residents.
- `flat/content/` owns Recoverable construction and roles, content decisions
  and evidence, and Candidate construction and disposition. `index.rs` owns
  the prepaid decision records, transitions and bounded history scan.
- `flat/conversion.rs` commits Split and Merge. `flat/retirement/` owns the
  accepted DELETE record, advancement and independently continued Cell return.

## Admission and exit

Flat records an offer and the independent successor's acceptance before
freezing the Cell. Begin checks the live original Holding, both logical grants,
the accepted request and the Cell's capacity in one Turn. It publishes the
Holding binding, active request and physical drain together. A transferred or
removed Holding invalidates the old offer even if the physical Cell survives.

Takeover consumes the recorded consent and changes the Cell's control
identity in the same Turn. It can proceed during Draining, Synchronizing
or Quiescent. Accessing retains its original operation until settlement.
Candidate construction and accepted DELETE use separate request variants.
Each requires its actual independent exit.

The Cell tracks Draining, Synchronizing, Quiescent and Accessing. A new byte
access consumes a Quiescent boundary and invalidates any prepared content
decision for that boundary in the same Turn. Open and Shut are physical gate
exits. Flat records the logical Opened, Released or Converted result in the
original request, including the exact boundary and whether takeover occurred.
Candidate publication starts at Quiescent without an intervening Open gate.
Restore, Resume, Preserve and Discard still require their original content
decisions. The return owner continues the physical refund separately.

The physical exit rechecks the exact round and `after` boundary immediately
before changing the gate. An earlier preflight, even under the same Turn,
does not itself prove that this boundary remains current. Logical request
completion follows the checked physical exit under their joint protection.

## Zero, Copy and recovery

Flat and Cell recheck their independent grants at Prepare and Accept.
The Flat receiver holds a linear prepared Cell access per side. The original
mapping remains in Cell until Accept transfers it to the receiver. Copy
preflights both sides before either registration, transfer, cancellation or
settlement. Each side covers at most 4096 bytes. The ranges have equal lengths
and belong to disjoint physical Cells. Cell's batch entry points check every
side before moving any mapping or settling any registration. A rejected batch
returns all original linear inputs; Flat restores them to the original receiver
before releasing the joint Turn. The single-side transfer methods stay private
to that Cell owner.

The receiver claims Ready once, executes outside all ordinary Turns, and
publishes Completed only after its last byte access. Accepted and Executing
retain the original mappings. Finish matches actual completion and both
original access identities, returns the mappings, clears both Holding receiver
links and leaves each Cell at its own Synchronizing boundary.
If the ordinary settlement fails during lookup or the joint attempt, the
receiver can replay its exact terminal result for that Flat, ordered sides,
original round and access identities. Recovery from either side continues
to use the original receiver.

The accepted DELETE owner can observe its original cursor through
`retirement_maintenance`. Either Copy side can rediscover the receiver
and the original pair. A recovery worker can cancel the exact preparation
or settle a completed operation even after revocation. A qualified worker
can also run a Ready effect using its original mapping and bounds.
An Executing effect retains custody until completion. The receiver's terminal
receipt remains readable after the Holdings and Cells retire, until acknowledged.

`Accessing` records an outstanding exception, not whether an executor is
currently touching bytes. Its relation to the receiver and physical custody is:

| Cell phase | Receiver state | Original physical mapping |
| --- | --- | --- |
| Accessing | Prepared | Retained by Cell |
| Accessing | Accepted, effect Ready or Executing | Retained by receiver |
| Accessing | Accepted, effect Completed | Retained by receiver until settlement |
| Synchronizing at this access ID | Just settled, Completed or Cancelled receipt | Returned to Cell |

Completion is published with Release ordering after the last byte access;
settlement observes it with Acquire ordering and matches every original access
ID. A retained Settled receipt imposes no permanent Cell phase: synchronization,
another exception, gate exit and retirement can all follow independently.

DELETE discovery also yields the original maintenance request ID from the
protected Holding. The eventual exit rechecks the exact request, maintenance
round, content decision and cursor. Once the Cell has been transferred to
its return position, physical refund can advance independently.

Cell uses the stable address of the original nonzero receiver only for equality
with the original Cell, round and non-reused access identity. Recovery takes
the original typed receiver reference from the checked Holding. The address
token confers no access or recovery authority.

## Holding replacement and content history

An insertion preflight supplies the future HeldAt and current tree position
under the owning Turn. Candidate preparation checks that identity before
publishing the Cell and Holding. Split and Merge verify exact, ordered inputs
and output coverage. Each slot's generation advances at most once per
instance issuance. A successful output-generation preflight proves the
original input slots can be reused. Replacement checks the net capacity and
recomputes insertion positions after removing inputs. Split and Merge can
replay the exact retained receipt after a failure anywhere in the attempt,
including original Cell and Allocator discovery.

ContentHistory can scan up to sixteen prepaid ContentIndex slots per call
under the original Flat and role Turns. The cursor identifies the Flat
generation and next slot. A read yields the actual retained decision, which
can be acknowledged only with matching terminal state and live history
authority. Restart a scan after concurrent publication or reuse to observe
new generations. Flat retirement uses the original retained count. If all
history authority disappears while a record remains, DELETE stays Shutting.

## Mapping and Projection transitions

A Mapping separately records explicit closure, `K` (Projections not yet in
Removing) and `R` (all retained Projections). The invariant is `0 <= K <= R`.
Project admission requires both an open Mapping and `K > 0`. Explicit closure
can coexist with `K > 0` while removal propagates to individual Projections.

`refresh_view` makes that propagation explicit in the internal API. It can
enter Removing, so it is not a read-only lookup. Public Projection observation
retains this existing behavior and remains diagnostic, not authority to access
the Cell or perform a native step. Entering Removing decrements `K` exactly
once; settlement decrements `R`. Address retirement requires `R == 0`.

The Projection's committed revision, rights and accepted access are private
to its transition owner. A Protecting target retains its own pending revision
and replacement access. Removing preserves any unsettled target as well as
the committed access until their original effects can be returned. Native
custody remains with the Context's effect storage throughout that process.

## Bounded storage and Turns

Zero uses at most nine locks. Copy uses at most seventeen with two disjoint
depth-four logical grants at independent positions and both physical grant
positions. Each byte grant comes from the originating Cell construction's
direct authorization. Effect recovery uses at most five locks and needs the
original Flat and Cell positions and receiver. No per-access allocation is
required.

Holding lookup and updates use the prepaid sparse tree. Split checks one
input and up to 32 outputs, and Merge checks up to 32 inputs and one output.
Each output recomputes its insertion using the modified tree under the same
Flat Turn. The split and merge workspaces cover up to 48 and 234 distinct
nodes respectively, including disjoint depth-four authorization paths.
DELETE maintenance discovery uses three nodes. Its Resident exit uses up to
six, and the independent Cell return uses three.

The following historical RV64 layout comparison was recorded from the
compiler's type-size output. Sizes are bytes under that measurement's target
configuration.

| Type | `44d0f217` | Recorded RV64 result |
| --- | ---: | ---: |
| Holding | 200 | 232 |
| MaintenanceRequest | 264 | 248 |
| Zero receiver | 312 | 296 |
| Copy receiver | 600 | 568 |
| CellSlot | 592 | 432 |
| AccessStore | 176 | 168 |
| AccessRecord | 96 | 96 |

Index encapsulation changes the RV64 FlatSlot from 224 to 232 bytes. The
resident DELETE record and return storage together remain 960 bytes. Its
maintenance observation grows from 128 to 144 bytes to include the original
request ID. ContentIndex remains 72 bytes. History cursor and result values
are 24 and 208 bytes and live in caller storage.

## Executable RAM publication

The writer retains its exclusive mapping while initializing code.
[`MappedRange::publish_image`](../metal/src/memory/access/treaty/ram.rs)
passes that virtual range to the Image's
[publication provider](../metal/src/memory/cache.rs). The provider must
cover every admitted executable RAM mapping. Select a range-cleaning
implementation if data visibility requires it, even on the same ISA.

| QEMU profile | Writer operation | Local fetch synchronization |
| --- | --- | --- |
| RV64 virt | Order coherent RAM stores with `fence rw, rw` | `fence.i` |
| x86_64 q35 | Order coherent RAM stores with `mfence` | Serialize with `CPUID` |
| AArch64 virt | Clean the range to PoU with `dc cvau` and `dsb ish` | `dsb ish`, `ic iallu`, `dsb ish`, `isb` |

Coherence is a platform and mapping prerequisite for the first two
writer choices. A fence cannot clean a non-coherent cache. Device table
publication has its own visibility point.

The selected local translation provider synchronizes instruction fetch
on the executing CPU after [executable leaf updates](../metal/src/memory/mmu/internal/installation.rs).
Each [installed peer](../metal/src/memory/mmu/internal/usage/peer.rs)
synchronizes before announcing installation. On a later edit the peer
acquires the publication, synchronizes the tree and fetch, and acknowledges
only if no newer edit dirtied its slot. A writer's return alone grants
neither remote coverage nor permission to retire the old backing.

### Publication selection

`limen_instruction_publication!` defines the unique
`LIMEN_INSTRUCTION_PUBLICATION` function used by `MappedRange::publish_image`.
`limen_cache_publication!` defines that writer through the full provider's
`InstructionPublication` blanket implementation, which calls
`Publication::instructions`. It also exports `LIMEN_CACHE_PUBLICATION` as a
`PublicationSet` with separate `instructions` and `device` slots.

The full table has no observed production reader in the source reviewed at
[`e78a1715`](https://github.com/shuyra-arche/limen/tree/e78a1715933a7b1d41e663ad6e0b30e6b67cd3c3).
This bounded finding does not establish absence of downstream consumers.
The public table, canonical type and both macro paths remain available.

The AArch64 [SMMU format](../metal/aarch64/src/mmu/smmu/table.rs) directly
calls its Backend's `Cache::device`, while
[startup](../metal/aarch64/src/processor/startup.rs) directly cleans its
launch record to coherency. Changing the Image binding does not replace
either operation. Their original admission, range and visibility obligations
stay with the native callers; routing them through a different provider
requires a separate review of those actual boundaries.

The [full-binding Host contract](../metal/tests/cache.rs) is an explicit
test consumer of both table slots and the mapped writer. Its executable is
separate from the [writer-only contract](../metal/tests/memory/access/publication.rs)
because each binding defines the same unique writer symbol. These tests
check linking, exact virtual extents and dispatch, not hardware fetch,
device-walker visibility or controller completion.

## Owned translation tables

The Metal MMU tree holds stable node generations, child custody, structural
preflight and original retirement. `TableStore<M, F>` pairs a linear material
contract with the backend's structural format contract. Common walks and
private subtree checks consume bounded entry-index paths. The backend supplies
per-level layout, actual empty entries and exact branch matching.

The [TableFormat contract](../metal/src/memory/mmu/format.rs) accepts a
layout for each level. For CPU trees, [InternalFormat](../metal/src/memory/mmu/internal/format.rs)
and [DescriptorEncoding](../metal/src/memory/mmu/internal/encoding.rs) share a
4 KiB table of 512 64-bit descriptors and a maximum depth of five levels.
Widening that budget requires revisiting traversal, claim storage, path
and node budgets and their tests. Server uses this CPU tree and its layout
directly during boot.

Internal MMU translates CPU addresses into index paths and manages leaf
claims, root installation, restore and hardware synchronization.
Its `LocalTableError` retains the exact native
switch failure or the common structural, acquisition, material or return
error. A root retains the original borrowed firmware
branch alongside its exposure, under the same node protection. An empty
descriptor is eligible for admission only after checking existing claims,
borrowed entries and retained child custody. Nest owns authorized spans and
Mappings. The original local Context is tied to the Nest generation; additional
Contexts have independently retained identities and custody. A Projection has
its own generation and directory position for its Mapping and Context. Removing
one Projection need not retire its Mapping or other Contexts' Projections.
The Unit retains its Context through Ended. Independent Cage custody and Metal
root installation continue to follow their original owners.

A native step claim and a positive Active result check the Cell gate, Span
and continuous grant ancestry under joint protection. Work claimed before
closure remains covered by the original access. A late completion advances
retirement if closure won. `unproject` checks the exact projection and current
committed revision under the Nest Turn. Additional execution and device
Contexts use their actual typed custody and admission qualifications. Their
effect storage and directory generations retain each original view through
removal; one Context's progress does not stand in for another's settlement.

The dedicated Cell adapter checks the original issuer, allocation layout,
Cell slot and TableStore generation under one Turn. It publishes the
private page and its original `PendRef<HoldingPosition>` together. Accept consumes that
`PendRef<HoldingPosition>` and leaves the original Cell and its unique accepted access in the
node. The MMU material contract permits initialization only through the
original private access. Hardware-visible access retains its original
physical mapping until traversal and software custody have ended.

Private abort or post-order retirement returns the exact allocation through
the allocator's original receiver. An inherited hardware branch remains
borrowed through the original installation. The supplied storage retains
detached nodes through actual synchronization, refund and acknowledgment.
Existing CPU profiles supply their own 4 KiB table geometry and bounded leaf
workspaces. External controller mechanisms retain their existing contracts.

The dedicated publication Turn uses at most four distinct nodes. A single
table/material operation uses two, branch publication and detachment use at
most four, and refund acknowledgment accesses at most two table positions.
Internal entry-index walking and private subtree validation use up to two at a
time. Internal translation preparation uses at most four. Two-root supply
publication uses at most eight, or six when the parent table and material are
shared. Supply preflights both subtrees and retains their original branch
positions and pending effects before the first native descriptor write.
Retirement retains one pending original page and allocator receipt at a time.
Supply retains at most two root publications and needs no new allocation to
finish an accepted publication.

The recorded RV64 compiler layout is 264 bytes per `TableStore`, 200 per node,
40 per branch slot and 280 per retirement cursor, including its 256-byte
pending refund position. `Usage` is 792 bytes, including the 192-byte
two-root supply slot and 128-byte prune slot. The Cell adapter's 160-byte
prepared page and 88-byte accepted page occupy alternative states in the node.
The physical table pages and Cell slots remain independently supplied.
