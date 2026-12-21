# Memory ownership

[Review](README.md) · [Operation checks](operations.md) · [Rust migration](migration.md)

## Contract for the split

A coordinate identifies a location. Reusing that location must never redirect
an earlier operation. A live holding authorizes its own operations only.
An accepted access keeps its original material until actual exit, even if
the logical location is now empty. The changes in this review keep these
observable rules and the existing Treaty encodings.

A **Lane** indexes records with disjoint half-open ranges and exact keys.
Flat positions use page offsets. Span reservations and Memo mappings use
two lanes of byte addresses. One Span can enclose several Memos. A direct
mapping needs no Span and must still respect every reservation and exclusion.
The reservation and mapping operations check those constraints together.
Physical extent ownership remains with the allocator. Multiple shared reads
can overlap and have separate registrations.

| Decision | Required evidence | Who owes the next step |
| --- | --- | --- |
| Select | Exact holding, whole byte interval, both grants, open admission and receiving position | The original Palm retains the Grip until cancellation or acceptance. A later transfer cannot redirect it. |
| Zero or Copy | Original request and successor, closed admission, completed drain, authority and prepaid capacity on every side | Care keeps the receiver, material and registrations through execution. Check the original receipt before retrying. |
| Map or Project | Placement, qualification, original grants, combined registration capacity and private native preparation | Each View retains its own access. The native provider retains the matching edit through actual completion. |
| Change rights or remove | Original View, revision, allowed change and matching completion evidence | Keep all potentially effective accesses until their withdrawal is confirmed. A sibling still retains its Memo. |
| Resolve a fault | Original reservation, authorized Deck, fixed source window, live publication, position generation and exact attempt | Pager retains the source relationship and request. Closing a source cannot convert its reservation into ordinary map authority. |

A preparation can be rejected without consuming the input. Before the first
irreversible handoff, validate every independently revocable grant and reserve
all required storage under the original Turn. After handoff, interruption
leaves the operation with a stable owner. A timeout, a missing caller and a
dropped borrow provide no evidence of completion. A retry must locate the
original decision, including after address reuse.

The operation that needs a joint decision owns the commit. Owners can share
one storage position and Turn without sharing a lifecycle. Relocating a joint
operation does not authorize an earlier publication or a narrower lock set.

## From a physical byte to a mapped address

The three coordinate modules can each [compile by itself](../../server/tests/basis/coordinates.rs).
Each file sits inside the issuer that can construct its private keys or
layout. Basis re-exports `cell`, `flat` and `nest`. The operation supplies
the relationship between the coordinates.

| Coordinate | Local question | Owner of the relationship |
| --- | --- | --- |
| [Cell](../../server/src/basis/material/cell.rs) | Which physical bytes belong to this slice of this generation? | [Material](../../server/src/basis/material/) retains the allocation, disposition, gate and registered accesses. |
| [Flat](../../server/src/basis/hold/flat.rs) | Which pages does this byte selection touch, and which position was issued? | [Hold](../../server/src/basis/hold/mod.rs) checks the live position and grants, transfers dispositions and records the result. |
| [Nest](../../server/src/basis/mapping/nest.rs) | Is an address range inside the window, and where is an aligned gap? | [Mapping](../../server/src/basis/mapping/) chooses the conflicting intervals, reserves Spans, places Memos and admits Views into Decks. |

A [Lane](../../server/src/lane.rs) checks overlap within one set of records.
It keeps the generation table and the search tree private. Hold and Mapping
look up an external position by its full key. A View or a Pager bond can
follow a retained slot only while it prevents removal under the Nest Turn.

A move out and back changes the holding key even at an identical
page. A guard can occupy the first page of a Span while only its suffix admits
a Memo. A reader can continue using a physical slice after a logical move.
Those three decisions need different evidence. Registering all three in one
interval index would reject legal overlap and lose the original reader.

### Follow a Cell access

Start with [Palm preparation](../../server/src/basis/material/grip/mod.rs#L137).
The holding supplies the byte range and rights. [Admission](../../server/src/basis/material/general/mod.rs#L73)
checks the live Cell generation and lends its open storage for the same Turn.
A pending preparation can still be cancelled.

The [Hint](../../server/src/basis/material/grip/access.rs#L129) verifies the
audience pair against the original preparation. This check moves no Grip.
[Acceptance](../../server/src/basis/material/grip/access.rs#L193) checks the
physical use with the other grants, including earlier uses of the same pool. The [book](../../server/src/basis/material/grip/book.rs#L246)
checks the exact Palm, source, range, rights and exclusivity before changing
the endpoint. The consumer keeps the original Grip until
[settlement](../../server/src/basis/material/grip/access.rs#L410).

[Closing admission](../../server/src/basis/material/general/mod.rs#L86) leaves
existing registrations intact. The [scan](../../server/src/basis/material/grip/scan.rs#L133)
cancels a pending Palm or finds the consumer responsible for an accepted use.
[Physical retirement](../../server/src/basis/material/general/mod.rs#L101) waits
for both ordinary and maintenance uses to drain. A failed attempt leaves the
[return position](../../server/src/basis/material/general/disposition.rs#L228)
intact. The [two-Palm test](../../server/tests/basis/material/mod.rs#L901)
checks this after each attempt and follows the original allocation through refund.

### What survives acceptance

An [Access](../../server/src/basis/material/grip/access.rs#L245) owns exactly
the Grip and its physical Pend registration. Follow a byte through the
following independent checks.

| Question | Where to look | Counterexample |
| --- | --- | --- |
| What keeps these bytes alive? | The original Cell generation and its [accepted Mark](../../server/src/basis/material/grip/book.rs#L236) | A closed Cell must still return the same bytes after the last access ends. |
| Who can start work? | The admission gate, grant chains and the actual consumer | A revoked control can cancel an unexecuted CPU write while the access still exists. |
| Which address reaches the bytes? | The CPU's retained mapping, the controller's bus window or the installed View | A valid physical range can fall outside the device window. |
| When can this use leave? | The owner of the outstanding effect | A device can lose its submission acknowledgement while still writing. Even after drain the result remains uncertain. |

[Direct acceptance](../../server/src/basis/material/grip/access.rs#L63)
checks the exact consumer and returns both registrations in the same Turn.
The [exclusive lookup](../../server/src/basis/material/grip/access.rs#L301)
checks both generations, the owner and the mode. One remaining shared use
cannot satisfy this check. The original Mark fixes the byte interval.
Exclusive use forbids narrowing. The [CPU](../../server/src/basis/material/general/direct/mod.rs#L235)
recovers the interval and rights before touching one byte. The
[fixed bus owner](../../server/tests/metal/platform/direct_dma.rs#L387) waits for device and
fabric drain, stops the source and orders memory before returning both
registrations. Neither consumer keeps a second copy of the physical terms.

A [View](../../server/src/basis/mapping/view/mod.rs#L246) needs both audience
selections on later admissions. A widening keeps the old access and its
selections effective until [native completion](../../server/src/basis/mapping/view/revision.rs#L361).
The replacement brings its own access and selections. Narrowing keeps the
original selections. Withdrawal checks all retained revisions before
returning either use. The consumer decides how many uses end.

### Device access

The [RV64 driver](../../server/tests/metal/memory/mmu/riscv64/internal/owned/user.rs#L736)
runs in U mode. It requests access to two functions, writes the EDU
source, destination, byte count and start registers, and yields. After
the original reads drain, the same program requests the peer alone and
writes the data back. Device commands never cross the privilege boundary.

The [fixture](../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L1266)
interprets the two granted choices and checks the IOVA against the
retained View. A different address, an unknown selection or a write
through a read-only View leaves both ports untouched. Each enabled
source owes an independent drain, including after partial enable.

For this exclusive RV64 root each [register loan](../../server/src/custody/internal/custody.rs#L44)
uses a single non-executable page with device PMAs. Keep its original
translation through any partial effect. After every User exit, including
a fault, withdraw all lent pages before consulting the device.
[Store probes](../../server/tests/metal/memory/mmu/riscv64/internal/owned/user.rs#L1387)
must fault before the first loan and after both withdrawals. Only the
[drain owner](../../server/src/custody/external/link.rs#L539) can establish
that earlier traffic has settled and the source has stopped.

The controlled program is trusted with every register on each lent
page. The IOMMU protects the mapped memory at page granularity.
The four-byte transfer length is a driver property. The guest uses
a private handoff on its exclusive root. General delegation to arbitrary
programs would require separate authority and preemption guarantees.
Neither Bare nor an untranslated bus confines arbitrary traffic, so
those fixtures retain their entire trusted control path.

### Map and Project

Map creates a Memo and its first View. Project adds a View to an existing
Memo. Both start with the actual native owner and a preparation in a Palm.
A caller can still cancel that preparation until joint acceptance.

1. **Discover.** A [Map position](../../server/src/basis/mapping/view/map.rs#L181)
   keeps the selected placement, range and original Span registration
   together. A [Project position](../../server/src/basis/mapping/view/map.rs#L280)
   borrows the request and keeps the observed Memo and Span registration.
   Discovery reserves no View. A candidate key from this step may be stale
   by the time the native owner has prepared the mapping.
2. **Recheck.** The original custody position names the exact Deck and
   local slot. [Map](../../server/src/basis/mapping/view/map.rs#L369) checks
   placement and conflicts again. [Project](../../server/src/basis/mapping/view/map.rs#L427)
   rechecks the Memo, receiving Deck permission and any recovery ceiling.
   The native owner checks its actual material. The [destination](../../server/src/basis/mapping/view/map.rs#L53)
   rechecks a resident selection or Pager attempt and supplies both grants.
3. **Accept.** Under the same Turn, [View::adopt](../../server/src/basis/mapping/view/map.rs#L491)
   checks qualification and audience, accepts the original Grip together
   with the registrations, then consumes the work that passed the native
   check. The Deck publishes the Memo or links the new View. Pager records
   a recovery decision before protection ends.

| Native owner | On refusal | After acceptance |
| --- | --- | --- |
| [CPU](../../server/src/custody/internal/view/map.rs#L44) | The Palm keeps the Grip. The CPU cancels its private translation and retains any unfinished cancellation. | [Handoff](../../server/src/custody/effect.rs#L134) changes the owner from the original request to the View in place. The View starts in `Installing`. |
| [Fixed](../../server/src/custody/fixed.rs#L48) | The unchanged physical path needs no undo. | The original control remains current at admission. The View starts in `Active` without an effect slot. |
| [Idle device](../../server/src/custody/external/view.rs#L53) | The descriptor stays empty. Ending the exclusive borrow leaves the position available. | The checked entry and the borrowed position travel together. The original position retains the leaf and the View starts in `Active`. |

Follow the CPU [Map](../../server/src/custody/internal/view/map.rs#L159) or
[Project](../../server/src/custody/internal/view/map.rs#L242) to its
[preparation result](../../server/src/custody/internal/view/map.rs#L319).
A refused preparation can leave private cancellation to retry. Accepted
work belongs to the exact View and effect slot. To [advance](../../server/src/custody/internal/view/advance.rs#L60),
select the original edit under protection, run it outside the Turn and
recheck the same View on return. Contention retries the edit. Other
installation or protection errors require withdrawal.

- [Installation](../../server/src/custody/internal/view/advance.rs#L132)
  activates only a still-installing View. Closure in between leaves work
  for withdrawal, even if the translation is active.
- [Protection](../../server/src/custody/internal/view/advance.rs#L157) checks
  the actual extent and rights. [Applying](../../server/src/basis/mapping/view/revision.rs#L361)
  a narrowing keeps the original Grip. Widening replaces it and returns the
  old registration. Interrupted protection retains every access that might
  still be effective. Both outcomes check the [successor and receiver](../../server/src/basis/mapping/view/mod.rs#L321).
- [Removal](../../server/src/custody/internal/view/advance.rs#L184) requires
  the original translation to be removed. Only successful logical settlement
  lets the provider [free its position](../../server/src/custody/effect.rs#L303).

The distinction survives withdrawal. A successful [device unmap](../../server/src/custody/external/view.rs#L275)
can leave a busy logical settlement. The slot still names the original
View even though it holds no leaf. A retry owes only that settlement.
Freeing the slot early would let another View reuse it. Repeating the
unmap could remove an unrelated translation.

### Maintenance and recovery

[Care](../../server/src/basis/care/) takes a request through consent, freeze,
drain, execution and return. The [placement](../../server/src/basis/hold/maintenance/)
guards the original Slot. The [physical gate](../../server/src/basis/material/general/admission.rs)
distinguishes open, held by an exact generation, and shut. The holder owns
the reason for closure. A maintenance round can retain its receiver across
revocation. An accepted Copy must complete before both sides can return. A delayed
Zero cancellation cannot consume a newer preparation in the same receiver.

[Content confirmation](../memory-maintenance.md#content-decisions) checks
the source and the exact physical boundary. Restore and Resume publish an
opening. Preserve and Discard return material. A closed Flat can report an
opening as cancelled while the old Slot still names its preparation.
[History](../../server/src/basis/hold/data/index.rs#L216) and the Slot resolve
that exact link on acknowledgement, or the replacing decision settles it first.
Acknowledging a confirmation receipt cannot open or release the Cell.

[Pager](../../server/src/basis/mapping/pager/) shares the mapping Turn so
that binding, admission and result publication can use private local keys.

[Resolution](../../server/src/basis/mapping/pager/resolution.rs) consults the
original decision before inspecting another Palm. Identical input recovers
the published View. Different input conflicts. A cancelled attempt stays
closed. If a View already exists at both endpoints, Pager checks its live
revision and the provider confirms the installed root and active translation.
Recording that observation leaves the second Palm intact. If only the Memo
exists, Project must admit a separate View. Releasing a request slot cannot
release the separate capacity charge for a recovered Memo that still has a View.

### Why recovery keeps separate records

Consider one missing page. An empty Flat can already have a source, an
authorized Span and a waiting fault. Later, the handler can acknowledge
the result while the page remains mapped. After withdrawal, the same
address can still be reserved. Each of those observations rules out
using one position for the whole operation.

**Before the first page.** The [initial batch](../../server/src/basis/hold/data/construction.rs#L97)
uses ordinary grouped consent and ten independently held Pend grants.
The group makes first publication indivisible. A receiver can later
release its grant independently. The [roles](../../server/src/basis/hold/data/contract.rs#L18)
describe which checks that grant can satisfy.

| Grants | Why the distinction matters |
| --- | --- |
| `ContentAuthority`, `ContentHistory` | A history reader may acknowledge an old decision without permission to confirm new content. The authority includes history. Discard still needs explicit consent. |
| `RecoverySource`, `Select` | Binding a source requires both grants. Selection alone gives neither a binding nor a physical byte grant. |
| `CandidateHold`, `Delete` | Placing a closed candidate requires an independent return path. The appointed retirement owner can close the Flat without gaining the right to discard its contents. |
| `CurrentMaintain`, `SettlementMaintain` | The successor consents independently. A retiring Resident can still need maintenance for settlement after ordinary admission closes. |
| `CurrentRelease`, `SettlementRelease` | Controlling maintenance does not authorize return. The controlled release path during retirement needs the settlement grant. A candidate also needs a prearranged withdrawal. |

The [consent check](../../server/src/basis/cage/receive/consent/issuer.rs#L397)
compares the supplied source and permit with the original offer. A
caller can present the right source with another Flat's permit. Two
private proposals can also name the same next Flat generation with
different page counts. [Both substitutions must fail](../../server/tests/basis/hold/recoverable.rs#L495)
before any published layout exists. Each permit keeps the exact Flat,
role and exclusive page end. Page offsets are unsigned and all founding
grants start at zero. The later [selected window](../../server/src/basis/hold/data/source.rs#L37)
can start elsewhere and keeps both bounds.

The Flat's [source](../../server/src/basis/hold/data/contract.rs#L100)
retains the original Root for further evidence distribution and the
issue to check the actual receiver. Knowing the issue cannot authorize
new distribution after Root closure. The decision table survives Slot
reuse. An empty table or an unbound source still belongs to that same
Recoverable generation. Neither event converts the Flat to ordinary use.

**One fault and two independent exits.** Pager uses the ordinary
registrations, generation table and result types for four different facts.

| Fact and owner | What would be lost by deriving it from another record |
| --- | --- |
| [Flat return address](../../server/src/basis/mapping/pager/binding.rs#L16) and [Bond](../../server/src/basis/mapping/pager/bond.rs#L21) | The Flat must reject a second binding and locate the original Span after revocation. The Bond holds the two actual source registrations, window, access ceiling, appointed User Deck when applicable, route and drain state. A Span key alone cannot return either registration. Settlement checks both ends before detaching them. |
| [Span source requirement](../../server/src/basis/mapping/span.rs#L42) | A reservation fixes its admission rule at publication. An ordinary Span has no source position. A source-backed Span retains its position through withdrawal. The [lookup](../../server/src/basis/mapping/pager/bond.rs#L269) checks the Span generation and the Bond pointing back to that Span under the Nest Turn. Only a matching Bond blocks removal on behalf of the source. |
| [Request and attempt](../../server/src/basis/mapping/pager/request.rs#L105) | A retry supersedes an attempt while readers still hold the request. Retry of a delivered attempt needs its original fault descriptor. A decision can be visible before its grant is returned. The saved input, View and revision allow exact replay even after the View disappears. Resuming execution still requires a live check. |
| [Recovered Memo count](../../server/src/basis/mapping/pager/mod.rs#L31) | The request and recovered Memo limits both equal N. Their occupancy differs. At N = 1, [acknowledging the request](../../server/tests/basis/mapping/pager/recovery_attempt.rs#L173) can free the request position while another recovered Memo would still exceed the limit. Conversely, the last View can leave before the request is acknowledged. |

A live Bond prevents reuse of its Span position. Once that Bond leaves,
another Span may take its source position while the first Span stays open.
The old Span can neither use the new source nor admit ordinary Map.
[Removing and reissuing the reservation](../../server/tests/basis/mapping/pager/binding.rs#L148)
permits a new admission rule at the same address. This requires one
indexed lookup and no withdrawal write to the Span.

The recovered Memo count is a derived index. Under the Nest Turn, [first publication and
final removal](../../server/src/basis/mapping/memo.rs#L49) charge and return
one unit per recovered Memo. Another projection, replay and acknowledgement
leave it alone. This takes one comparison at admission instead of scanning
all Memos and classifying their placements. It adds no per-request copy
of the charge and no per-Memo flag. The original Span remains discoverable
until the last View leaves.

### What remains in Cross

Use [Cross](../../server/src/cross/) when separate owners must agree on
one change to execution, a wait, a holding or a message. Map and Project
finish their joint decision in the Deck's Turn. Each View retains its
own access. A pending native edit stays with its CPU or device owner.
Cross has no separate mapping record or cleanup queue.

A processor fault adds an independent decision. The [native owner](../../server/src/custody/internal/fault.rs)
checks the captured departure. Pager checks the request and source. The
[fault continuation](../../server/src/cross/continuation/fault/) still
owes the stopped Unit a valid resumption or an ending.

1. [Wake](../../server/src/cross/continuation/fault/parked.rs#L140) checks
   the original attempt, access and wait before making the Unit ready.
   Repeated notification must preserve the same wait.
2. The View can leave the Deck **after wake**. [Resume](../../server/src/cross/continuation/fault/parked.rs#L203)
   checks the original execution and [published access](../../server/src/basis/mapping/pager/view.rs#L40)
   again. If that access has gone, it restores the wait and returns
   `Ok(None)`. A ready queue entry alone cannot restore a saved frame.
3. The [RV64 test](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L997)
   tries both orders. A retained View permits resumption. Withdrawal
   between wake and resume leaves the original wait cancellable. Ending
   the Unit cannot undo an already accepted publication.

The [maintenance](../../server/src/care.rs) and [reservation](../../server/src/span.rs)
Cage entries share [discovery](../../server/src/cross/holding/mod.rs#L212)
and [admission](../../server/src/cross/holding/mod.rs#L274). Discovery compares
the handle with the trusted Cage before retaining it. The handle already
names that Cage generation. A bound operation additionally retains the
issuing Unit and its exact binding. A delayed worker must prove both
again and find the original typed installation. Neither the wire value
nor a matching Pend at a reused position can substitute for that proof.
The extra Cage and Unit Turns require no extra Pend pins.

Care retains its own consent and freeze. A prepared Span delivery retains
the original source and receiving position until the issuer checks both.
Neither entry stores an additional completion history. [CPU, fixed and external custody](../../server/src/custody/)
retain their distinct native obligations. Basis has no dependency on Cross
or a native provider. The [layout check](../../tools/check-layout.sh) guards
this import direction, including grouped imports.
