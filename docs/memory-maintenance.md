# Flat and Cell maintenance

The [coordinate modules](relations/memory.md) describe physical bytes,
logical pages and address windows. The Rust owners under `server/src/basis`
supply the relationships. `material` retains the physical instance, gate and
registered accesses. A Slot in `hold` owns a disposition at an exact Flat
position. `care` coordinates the request, receiver and result. `mapping`
retains reservations, Memos and Deck membership. Each View projects a Memo
into a Deck and owns its accepted access, revision, pending protection and
continuous grant registrations. `pager` binds the original recovery source
and request. Native custody owns translation effects. The allocator owns
physical conversion and refund.

The logical contract is described in Document Limen's
[Context and Projection model](https://github.com/shuyra-arche/document-limen/blob/99177591a3f9942386025bebd8082e97d1d7b522/server/basis/nest/context-projection.md).
The following describes the Rust implementation.

## Coordinates, identity and storage

- `hold/slot.rs`, `mapping/span.rs` and `mapping/memo.rs` use the same
  `Lane` for disjoint half-open intervals. It owns the generation table
  and tree. A Flat uses pages. The two Nest layers use bytes. Each layer
  checks overlap independently.
- `hold/slot.rs` gets the Flat namespace from its Lane. One key contains
  the Flat, position and generation. `HeldAt::flat()` projects that namespace.
  The start remains part of the exact input after removal. Construction
  binds the lane to the permanent FlatStorage and its issued generation.
  That position identifies the lock. The last generation remains in the
  lane after retirement. The initial supply can move before first issue.
- Flat, request and decision identities share the opaque `Id`. A local
  decision keeps the content role when its enclosing Flat is implicit.
  An ordinary Slot key alone cannot stand for a content decision.
- `mapping/mod.rs` issues the Nest generation once. `EntryId` uses a location
  for the Nest itself and typed directory keys for Span, Memo, Deck and
  recovery requests. A first management holding contains that exact NestId.
  Resolve the live branch before acting on the identity. Private Span,
  Memo, Deck and View positions are local. Validate the supplied parent
  at the original owner before using a local key. A View retains both
  endpoints through unlink, so their slots suffice inside the joint Turn.
  A Link keeps its Deck.
  Cross-Turn locators, retirement receipts and exclusions keep full keys.
- `RegionStorage`, `TableStorage`, `Supply` and `OrderedSupply` carry the
  actual typed records and any required links. A supplier can construct
  empty storage. The owner controls allocation, mutation and settlement.
  A private reservation counts as occupied through its final return.
  A full table may still regain capacity. A nonempty table with no free
  slot and no occupied slot has permanently exhausted every position.

## Slot operations and maintenance

`hold/request.rs` and `hold/maintenance/request.rs` specialize the same prepaid
request and ticket. The owner admits the exact input and chooses its result.
Flat state, requests and synchronous receipts use separate instances of the
same protected position type. Conversion and confirmation each need one independently occupied
receipt, while only the requests retain observers across cancellation.
Hold and Transfer replace a destination coordinate with the newly issued
HeldAt. Release adds the original Cell identity. The retained operation
can reproduce both input and receipt after the source disappears. A reader
retains the original position across cancellation. Acknowledgement of a
visible result waits for the last reader.

[Hold](../server/src/basis/hold/mod.rs#L197) preflights the entire range and
original grant before taking the private or shared disposition. The checked
insertion belongs to that Turn. [Transfer](../server/src/basis/hold/mod.rs#L294)
rechecks the planned Cell and moves the disposition with admission open.
[Release](../server/src/basis/hold/mod.rs#L395) and ordinary DELETE check the
return position before withdrawing the same Cell and shutting admission.
The return position keeps the debt to the allocator while old uses drain.
The retained request can answer a retry even after refund.

`hold/maintenance/` rechecks the live Slot, both grants, independent consent and
Cell capacity in one Turn. A transfer or replacement invalidates the offer
even if it moves the same Cell. Begin publishes the Slot binding, active
request and physical drain together. The Cell owns the current controller.
An unconsumed successor observation must still locate the consenting
installation when the caller disappears. It cannot act as a holding.

[Begin](../server/src/basis/hold/maintenance/request.rs#L156) consumes a
consented offer only after the Cell accepts the freeze.
[Takeover](../server/src/basis/hold/maintenance/request.rs#L186) consumes
the promised succession only after the Cell changes controller. Repeating
consent never changes the controller. A refused takeover leaves it available
for another attempt. [Advancement](../server/src/basis/hold/maintenance/mod.rs#L331)
returns after each drain step. The next call performs the visibility barrier
outside the Turn and rechecks the original round and last access.

Draining, Synchronizing and Quiescent permit takeover. Accessing keeps the
original operation through settlement. Candidate and DELETE rounds have no successor.
Their allowed exits follow the actual disposition and the appointed owner.
A byte access consumes a Quiescent boundary and invalidates a prepared
decision for that boundary. [Gate exit](../server/src/basis/hold/maintenance/mod.rs#L67)
rechecks the exact round and last access before writing. In the same Turn the request receives the Opened,
Released or Converted result, original boundary and takeover outcome.

## Zero, Copy and recovery

Follow one Copy from [prepare](../server/src/basis/care/copy.rs#L109)
to [admission](../server/src/basis/material/general/care/usage.rs#L333),
[execution](../server/src/basis/care/receiver/effect.rs#L18) and
[settlement](../server/src/basis/care/receiver/mod.rs#L490).
Zero follows the same path with a single write side. Copy reads the first
side and writes the second. The receiver derives these rights again at
admission. Each side covers at most 4096 bytes. Copy requires equal lengths
and disjoint physical Cells.

Preparation checks each logical and physical grant, range and prior boundary.
A Cell reserves its exception position for the receiver and keeps its mapping.
The [receiver](../server/src/basis/care/receiver/mod.rs#L178) holds the original
slots and [requests](../server/src/basis/material/general/care/usage.rs#L92)
through admission. A single optional array pairs each mapping with its Pend
registration. If the two grants share a pool with only one free edge, admission
fails before either mapping moves. Both requests remain available for retry
or cancellation.

| Receiver owns | Mapping owner | Legal next step |
| --- | --- | --- |
| Original requests alone | Cells | Accept or cancel the entire operation |
| Requests and all material, effect Ready | Receiver | Claim execution once |
| Requests and all material, effect Executing | Receiver | Wait for the executor |
| Requests and all material, effect Completed | Receiver | Finish the entire operation |
| Ordered history and outcome | Cells at settlement | Replay or acknowledge the result |

The executor runs outside ordinary Turns and publishes Completed with Release
ordering after its last byte access. Finish observes completion with Acquire,
rechecks every original registration target and pool, returns the mappings and clears
the receiver links. Either Slot can rediscover the whole operation after
revocation. Recovery can cancel a preparation or finish a completed effect.
Only a qualified executor may run an unclaimed effect. See [who can retire a use](relations/settlement.md).

Cancel and finish both move the Cells to Synchronizing. The outcome records
whether the byte operation ran. Replay checks the
original slots, rounds and access keys even after the Cells retire. Only the
matching acknowledgement frees the result position.

## Content decisions

[Action](../server/src/basis/hold/data/mod.rs#L130) determines the legal
pair of Flat phase and publication, the required source role and the exit.
[Confirmation](../server/src/basis/hold/data/confirmation.rs#L170) checks
that rule before publishing the decision, evidence and independent receipt
in the same Turn. The actual content source attests the version. A completed
byte copy cannot establish that fact.

| Action | Required content | Flat phase | Commit |
| --- | --- | --- | --- |
| Restore | Candidate without a publication | Living | Open and publish this decision and version |
| Resume | Resident at the requested version | Living | Open and publish this new decision at the same version |
| Preserve | Resident at the requested version | Living or Retiring | Release to the original return position |
| Discard | Resident and explicit discard authority | Retiring | Release to the original return position |

[Open](../server/src/basis/hold/data/disposition/mod.rs#L104) and
[release](../server/src/basis/hold/data/disposition/retirement.rs#L170)
verify the actual evidence and current physical boundary before committing.
The two release routes check either live authority or the accepted DELETE
head. Only opening changes the publication.

Follow the [original record](../server/src/basis/hold/data/index.rs#L28)
through closure. A pending Restore or Resume immediately reads as cancelled.
The Slot can still owe its original link. Failed replacement leaves that link
intact. Successful replacement consumes it before publishing the new link.
Later acknowledgement can detach only the exact original preparation.
The [regression](../server/tests/basis/hold/content.rs#L657) covers the same
version under a different decision and a delayed acknowledgement.

## Replacement, content history and DELETE

`hold/conversion.rs` checks exact ordered coverage and the net position
shortage before conversion. Each Slot issuance spends one generation of the
Flat-wide nonrenewable budget. A position's local issue count cannot exceed
that total. If every output still fits that budget, all removed input slots
are reusable. Each output recomputes its insertion after the preceding tree
edit. A retained Split result supplies its cuts through the ordered output
starts. Cell identities retain the exact storage addresses for equality
checks. They never allow dereferencing an integer. Merge keeps ordered input
keys, requests, control identities and physical boundaries for exact replay.

`hold/data/` owns the source, decisions and evidence. The original issuer
offers the full `Spec`. A role alone cannot substitute for the action,
version and boundary. A declared specification grants no access without
the original issuance, consent and live receipt. The prepared decision
records its original residence, including the publication identity. An equal
version from a different decision is insufficient. Discovery examines at
most sixteen history positions per call and uses an exact Flat generation
and next index. Restart after concurrent publication or reuse. A matching
terminal state and live history authority are needed for acknowledgement.
The original decision table retains history independently of the Slot.

Returned objects share the same Flat and DELETE storage. The permit type
distinguishes ordinary publication from a Recoverable group. Both return
their original parts. Only an ordinary object can start a new ordinary
publication cycle. The group needs ten consent positions, the issuer,
its shared Pend pool, the Flat, preparation, retirement, directory, object
and Root. A nested directory may add one authority, for at most 19 Turns.
Replaying a successful publication uses only preparation and issuer history.

`hold/retirement/` binds the independently prepaid DELETE owner. For a
Recoverable Flat, `FlatRetirement::with_recovery` claims a separate consent
target once. Keep this owner through retries and reuse. The borrowed
`delete_receiver()` permits consent and withdrawal.
Acceptance checks the appointed installation and settles that grant in
the same Turn. Ordinary Flats need no extra target. After acceptance the
tree can only shrink. Each step discovers the current minimum and rechecks
that exact head in the final Turn. Another valid release may already have
removed it. A Resident needs the original Preserve decision. A Candidate
can be withdrawn by its appointed owner. Logical retirement waits for all
Slots, source binding and history to settle. A transferred Cell can still
await an independent refund.

## Mapping and projection

Map checks full containment in an optional Span, or complete disjointness.
New reservations and final Span release reject overlap with any retained
Memo. The containing Span therefore remains derivable until the last unlink.
A Memo stores its byte start. Equal lengths and the surviving View's Cell
give the original target even during Removing. Every Project and Protect
must preserve that slice.

Revocation and source settlement visit Memos using the same circular walk
as whole-Nest retirement, restricted to the original reservation. Each
step needs at most two lower-bound searches. Retaining the next address
on each Span lets a blocked device keep its Memo without starving another
one. The cursor grants no access. Before any action the original key and
required authority must still match. Final release checks both layers.

The Memo's membership list counts all retained Views, R. The removing subset
gives the remaining admitted count K by subtraction. Explicit closure and
K are independent. After the initial View, Project requires an open Memo
and K greater than zero. `refresh_view` can propagate closure and enter
Removing. Only the first withdrawal contributes to the subset. Unlink
decrements both the subset and R after native settlement. Removing can
retain the committed access and a pending replacement. Independent source
exclusions can survive the last View and its Deck.

[Pager](../server/src/basis/mapping/pager/) shares the address Turn. Its
source binding keeps both ends discoverable after closure. The reverse key
lives beside the content issue. A withdrawn Span cannot admit an ordinary
mapping until the reservation itself is removed and reissued.

The original Flat Slot is the live recovery publication. A bound Span and
retained View prevent replacement of that content. Admission rechecks the
page, publication, physical slice and both original roles. A recovery request
keeps its own result until acknowledgement, including the two local Memo and
View keys with generations, the original Deck, input and observed revision.
A subsequent Protect can change the current revision. Removing the View
cannot erase a receipt. Request reuse and the number of recovered Memos
are separately limited by the same supplied capacity. Request allocation
takes the first free-chain entry, including the most recently returned one.
Retries change only the attempt and preserve the request's observers.

## Bounded storage and Turns

The following are prepaid workspace capacities. Identical protection items
can coincide. Pins retain stable positions independently of Turn nodes.
For the current depth limit of four, a holding reserves seven nodes and four
pins. A consent receipt reserves four nodes and one pin.

| Operation | Turn nodes | Pins |
| --- | ---: | ---: |
| Ordinary pair admission or Zero preparation | 17 | 8 |
| Copy preparation | 33 | 16 |
| Zero / Copy settlement or effect recovery | 5 / 9 | 1 / 2 |
| Split / Merge with up to 32 parts | 52 / 300 | 8 / 132 |
| DELETE acceptance / maintenance discovery / ordinary handoff | 6 / 3 / 5 | 1 / 0 / 0 |
| Controlled / DELETE Resident exit | 16 / 9 | 3 / 1 |
| Recovery request admission | 23 | 10 |
| Ordinary / Resident / recovered CPU mapping | 17 / 26 / 39 | 8 / 10 / 18 |
| Content history discovery | 5 | 1 |

Scope and generation checks and known table positions take constant work.
Interval lookup and conflict checks use the corresponding balanced tree.
A retained View unlinks from its two membership lists in constant work.
Publication and final Memo removal can also visit the Span tree. Lookup by
source on a Deck walks that Deck's links. For dispatch, check draining
owners first, then the original source generation, then the matching Link.
A stale source needs no list walk. One held Turn covers the parent gates,
Link, qualification and installation. A shared offer borrows the prefix
of caller scratch that it completely overwrote. Keep one count in the
counted profile or the exact Unit positions in a tracked snapshot. Native
and logical Peer positions have equal capacity but distinct return duties.
A return between reap and a new offer still needs the original Link.

Discovery by Span can scan all prepaid request positions. The bound
on one step does not limit the number of attempts needed for a busy
native effect, revoked grant or late reader.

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
Contexts use their actual typed custody and admission qualifications. Each
original View stays in its directory until its own removal settles. It
stores an optional local slot. The retained Deck identifies the provider.

An internal provider keeps each private translation with its exact `material::grip::Id` in
the prepaid position. Failed cancellation retains the remaining native
claims there. Joint admission replaces the request with the original ViewId.
An idle device can instead keep the exclusive borrow from capacity check
through joint publication, so rejection leaves its position vacant.
The provider returns the actual slot at the handoff. A deferred
activation must keep one. A completed idle publication also supplies one,
while a fixed mapping completes without any leaf slot.

The permanent CPU owner keeps a private position in its borrow of the
effect table. Temporary device borrows pay for no private position.
After cancellation stalls the provider can still be withdrawing a
different published View. Either can finish first. New preparations
stay blocked until both obligations end.

An editor verifies the slot and ViewId and borrows the native material in
place. The retained slot and edit direction survive a pending or failed
poll. The slot cannot be reused while the edit is outstanding. A retry can
recover its exact owner there. Reuse with a new ViewId rejects old evidence.
The provider retains one editing position per independent usage. Shared
native evidence and the logical revision still need their own checks.

A device position holds the exact ViewId and an optional original leaf.
Commands take their range from the leaf. An idle device cannot revise
access in place. The retained first revision has the original rights and
qualification. The Memo's byte interval and the accepted Cell access
identify its physical extent. Recheck the owner, interval, rights and
native address before withdrawal. On native refusal the same leaf stays
in its position. After a successful unmap the position stays occupied
without a leaf until logical settlement succeeds. A retry reconstructs
the same terms under protection without removing a descriptor twice.

The dedicated Cell adapter checks the original issuer, allocation layout,
Cell slot and TableStore generation under one Turn. It publishes the
private page and its original holding together. Accept consumes the
holding and leaves the original Cell and its unique accepted access in
the node. The MMU material contract permits initialization only through the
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

The RV64 release layout for the internal Cell adapter with
`nightly-2026-11-25` is 240 bytes per `TableStore`, 176 per node,
40 per branch slot and 280 per retirement cursor, including its 256-byte
pending refund position. `Usage` is 856 bytes, including the 192-byte
two-root supply slot and 128-byte prune slot. The Cell adapter's 88-byte
prepared page and 64-byte accepted page occupy alternative states in the node.
The physical table pages and Cell slots remain independently supplied.
