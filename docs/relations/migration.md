# Rust migration for relationship owners

[Review](README.md) · [Flat](flat.md) · [Nest](nest.md) · [Operations](operations.md)

Rebuild providers and consumers together. This changes Rust source contracts
and the layout of caller-supplied storage. The Treaty operations and encodings
are unchanged. Treat opaque IDs, debug output, offsets and supply sizes as
implementation details. Do not persist them as a wire format.

## Coordinate and owner paths

The change from [55b304da](https://github.com/shuyra-arche/limen/tree/55b304dacb30b5d9d3c284f6c0e4062010cf382d)
moves trusted Rust entry points. Use the following paths relative to
`limen_server`. Rebuild callers against this revision. The [ownership
walkthrough](memory.md) explains which value survives each handoff.

| Earlier path | Current path |
| --- | --- |
| `basis::cell` | `basis::cell::{CellId, Slice}` for coordinates. Use `basis::material` for `CellStorage`, grants, disposition, `grip`, `direct` and `table`. |
| `basis::flat` | `basis::hold` for `Flat`, `FlatId`, `HeldAt`, Slot requests, conversion, content and retirement. `basis::flat::HeldAt<S>` is the general position. |
| Maintenance names in Cell and Flat | `basis::care` for requests, control, receipts, rounds, `CareSlice`, `CareZero` and `CareCopy`. |
| `basis::nest` | Keep `logical_address` and `logical_range` here. Use `basis::mapping` for owners, Span, Memo, Deck, View and native qualification. |
| Recovery types and `nest::delivery` | `basis::pager` and `basis::pager::delivery`. The latter exports `Error` for the former `DeliveryError`. |
| `cross::custody` and `cross::usage` | `custody` for translations. A fixed consumer retains its `basis::material::direct::Access` locally. |
| `cross::fault` | `cross::continuation::fault` for Unit suspension and termination. Fault requests and their delivery belong to `basis::pager`. |
| `cross::maintenance` and `cross::span` | `care::Error` and `span::{Error, ReserveDelivery}`. The typed holding still comes from `cross::holding`. |

The internal range index is now `crate::lane::Lane`. Keep `Range`
for bounds and `Memo` for a mapping. `map` and `project` are operations.

### Mapping callers

Call the same CPU, fixed and device custody methods as on
[07031f48](https://github.com/shuyra-arche/limen/tree/07031f48936724d3c298811bb8e3f6df6479cf3c).
The change to [joint acceptance](memory.md#map-and-project) is internal
to Server. Keep the original Palm on refusal. An accepted View owns the
access even while CPU installation is pending.

Metal now re-exports [`PreparedPage` and `CheckedPage`](../../metal/src/memory/mmu/external/usage/mod.rs)
from `metal::memory::mmu::external::usage`. Callers can name the values
already returned by idle page preparation and checking. Their fields
remain private. Checking consumes the prepared page. Publishing consumes
the checked entry and remains unsafe. Keep the same protected Turn and
exclude walkers throughout publication.

### Calling maintenance

Use the request, ticket and round returned by the original owner. An
ordinary offer and acceptance use these arguments in order.

```rust
let ticket = request.prepare(flat, at, maintenance, current, successor.reference(), mode)?;
ticket.accept(flat, at, successor, mode)?;
let round = ticket.begin(flat, at, current, mode)?;
let phase = round.phase(flat, at, mode)?;
```

The controller and successor must still pass the original checks. The
observer of a grant cannot act on it. `ticket.cancel(current)` withdraws
an unbegun offer. A begun round retains the original ticket for takeover,
reopening or release. Keep `at` and the actual grants with the caller.

| Task | Receiver and methods |
| --- | --- |
| Resident consent or DELETE | `request.prepare_resident`, `ticket.accept_resident`, `ticket.begin_resident`, `ticket.takeover_resident`, `request.begin_for_delete` and `delete.maintenance` |
| Control or advance | `CareControl::resident`, `round.phase`, `round.advance`, `round.receiver`, `round.observe_quiescence` and `round.accesses` |
| Take over or leave | `ticket.takeover`, `ticket.open` and `ticket.release` |
| Work on bytes | Call `prepare`, `accept`, `cancel` and `finish` on the same Zero or Copy receiver. Pass the original Flat or ordered pair of Flats. Execute `clear` or `copy` only after acceptance, with the existing safety preconditions. |
| Cage maintenance | `request.prepare_from_cage`, `ticket.begin_from_cage` and `issuer.share_maintenance_to_cage` |
| Cage reservation | `ReserveIssuer` provides `share_to_cage`, `transfer_to_cage` and `derive_to_cage`. Call `reserve_from_cage` on the original internal Custody. |

The native `map`, `map_resident` and `project` entries retain their safety
requirements. The final Deck commit and the source-binding mutations stay
private. Receiving a View ID grants no permission to repeat that commit.

## Physical access via Grip

Import `limen_server::basis::material::grip`. The old names in `cell` have
no forwarding aliases. Rebuild code that names them, including storage
declarations and match arms. The boot layout report uses the new names.

| Former Cell name | Rust path | What to keep |
| --- | --- | --- |
| `UseRequest` | `grip::Spec` | Requested rights and audience. The original holding must still authorize them. |
| `UseStorage<N>` | `grip::Pool<N>` | Prepaid metadata supplied to `CellStorage::for_general`. |
| `UseReceiver` | `grip::Palm` | The stable receiving position used by preparation, selection and cancellation. |
| `UseId` | `grip::Id` | The original Cell instance and the exact generation of its registration. |
| `UseConsumer` | `grip::Consumer` | The target of withdrawal for a live effect. |
| `UseCursor`, `UseDiscovery` | `grip::Scan`, `grip::Step` | The cursor and one bounded observation during draining. |

A successful `Palm::prepare` or `Flat::select_shared` leaves the unique
`Grip` in that Palm. Pass the original Palm and its returned ID to the
consumer. On rejection the preparation remains cancellable there. Acceptance
moves the Grip into the consumer's `grip::Access` together with the actual
Pend registration. The consumer then owes settlement even if its caller
exits. A later preparation in the same Palm has a different identity.

`Grip` and `grip::Hint` are internal. A Hint only selects the participants
to protect. Acceptance rechecks the original identity, source, receiver,
extent and audience under that protection. For Zero and Copy, keep using the
original receiver and ordered access IDs. The receiver keeps each request
through admission. It derives the required rights from the operation and
side, then acquires every mapping and Pend registration together. Both
ownership arrangements report the same public `CarePhase::Accessing`.
See [Zero, Copy and recovery](../memory-maintenance.md#zero-copy-and-recovery).

The change leaves `Range`, `Memo`, the generic `identity::treaty::Use`
and Pend's own registration types in their existing roles.

### Device access

The fixed PCI owner has left Server. An independent trusted consumer
publishes a permanent `direct::Control`, prepares for that exact audience
and supplies an empty position to [accept](../../server/src/basis/material/general/direct/access.rs#L27).
The preflight converts the physical extent using the original platform
path. Reject before any native effect. Once accepted, preserve the pair
even if enable or submission fails. After independent stop, ordering and
drain, call [settle](../../server/src/basis/material/general/direct/access.rs#L82).
A failed retirement leaves both registrations in the original position.
The consumer retains any result and acknowledgement policy.

For a [projected View](../../server/src/custody/external/access.rs#L92),
install the original `Drain` through `attach_drain`. Select the members
and rights before admission. Each port can enable once. After admission,
an issuer error leaves the association closed to replay. Keep advancing
the original association and use `detach_drain` only after withdrawal.

For [RISC-V Bare](../../metal/riscv64/standard/src/mmu/iommu/fixed/group.rs#L191),
pass the device check at admission and opening. Keep the acknowledgement
with the caller. `Group::drained` observes the original stop cursor.
An uncertain enable consumes that member's opening.

The [RV64 example](memory.md#device-access) delegates a whole register
page to its dedicated User through [lend_registers](../../server/src/custody/internal/custody.rs#L44).
Supply a separate permanent native translation position per loan. If the
position is occupied after any attempt, [withdraw](../../server/src/custody/internal/custody.rs#L100)
before touching the registers again. The original owner must exclude
other entrants and retain the device through withdrawal and drain.
These trusted native calls introduce no Treaty operation or DMA ABI.

## Pass the original identity

| Earlier use | Current use |
| --- | --- |
| Construct a slot from a `SlotId` or read `HeldAt.flat` | Keep the returned `HeldAt`. Read `held.flat()` and `held.start`. Look up the current holding before acting on it. |
| Construct a `SlotOperation` variant | Use `hold_private`, `hold_shared`, `transfer` or `release` on `SlotOperation`. The constructor fixes the legal inputs. Only successful publication can supply a new position. |
| `NestManagement` or `CageBind` as a separate permit value | Use `NestId` or `CageId` as the permit payload. Keep the actual issued holding, parent checks and original distribution path. A public identifier cannot substitute for them. |
| `Placement` enum | Use `None` for a direct mapping and `Some(span)` for one contained in the original Span. |
| Project a recovery window by keeping a borrow of Flat | Keep the owned `RecoveryWindow` and borrow it to select a page. Retain the original Flat identity when separately needed. A `ResidentPage` still borrows the window. |
| `ContentEvidencePermit`, `permit.spec()` | Use `hold::data::Spec` directly and `spec.evidence_role()`. Continue issuing and resolving through the original receiver. Constructing the terms cannot issue evidence. |
| `Residence` or a separately chosen content exit | Match the actual optional publication at the content owner. The decision's action determines the allowed exit. |

## Keep the result with its owner

- For recoverable DELETE, construct `FlatRetirement::with_recovery(target)`
  once. Keep that owner resident through publication retries. Borrow
  `delete_receiver()` for consent. An ordinary `FlatRetirement::new()` has
  no recovery receiver. Give the cooperating constructor only the consent side.
- Read `FaultNotice::attempt()` and `target()`. The target includes the
  requested access derived from the fault cause. Preserve the issued claim
  for queue operations. A particular head may be claimed again after release.
  The former `nest::delivery::MessageId` is gone.
- Use `ViewObservation` methods `phase()`, `access()`, `revision()`,
  `target()` and `target_access()`. On `ViewRetired`, compare the original
  `observed_revision` with `revision()`. Read `access()`, `target_revision()`
  and `target_access()`. A withdrawn narrowing still has a target revision
  even though it needed no second access.
- Use `WaitSource::Nest { condition, permit }`. Select
  `NestCondition::Accessible(view, revision)` or
  `NestCondition::Recovery(attempt)` and supply the actual Deck INSPECT grant.
- Copy and Mapping re-export the same `Retirement` answer. Internal and external
  custody re-export `InstallationProgress`. Retiring a logical owner does
  not certify that another owner's native material was returned.

## Preserve each caller's role

- Keep using the opaque `Participation` returned by a Room or occupancy.
  Charging requires the `FundId` issued by funded attachment. Both refer
  to a Room, a slot and a non-reused round. They remain distinct Rust types.
  The optional Fund selects the dispatch queue. Closing new admissions to
  a Fund leaves existing admissions eligible for their own queue.
- A `PullKey` can acknowledge one request. Retain the original `PullSlot`
  separately to recover a lost reply with `current()`. After reuse, the old
  key cannot discover or acknowledge its successor.
- A cancelled wait can have a source. Preserve the returned source index
  for source cancellation and its absence for target cancellation. Taking
  the result once still leaves the Unit's retained stack.

## Follow the caller's scan position

Keep a mutable `Option<ContentHistoryCursor>` initialized to `None` and pass
`&mut cursor` with a nonzero budget to `discover_content_history`. A successful
match advances it and yields `Found(decision)`. `More` can mean that an empty
region consumed the budget. Continue from the same cursor. Only `End`
resets it. Rejection leaves the cursor unchanged.

Several former enums are aliases of the same discovery mechanism. Match a
qualified variant such as `material::grip::Step::Found((consumer, id))` in place
of `Accepted { consumer, access }`. Use `RetirementProgress::Found(id)` in
Pend and `ReleaseProgress::Found(())` in pool release. A type alias supports
qualified variant paths but cannot serve as the module in a variant import.

Recovery request allocation now takes the free-list head. A returned usable
position can precede a lower vacant index. Compare issued keys and attempts.
Do not depend on lowest-slot allocation. Fault delivery retains FIFO
order independently of that choice. The last issued sequence remains
receivable when no more sequences can be allocated.

## Supply storage explicitly

| Owner | Supply |
| --- | --- |
| Nest exclusions | Give `track_exclusions` a nonempty static mutable slice of `Option<Exclusion>` initialized to `None`. Install it once before publication. |
| Shared native membership | `SharedPeers<N>` is two `PeerSlots<N>` supplies. Hand off the required exclusive borrows once. The two capacities must agree. |
| Shared link snapshots | `SharedAssociations` is an unsized slice. Supply a mutable array of empty entries coerced to the slice. Keep its overwritten prefix borrowed through revalidation. |
| Funded periods | Replace `PeriodRecord::EMPTY` with `None` in a nonempty slice of `Option<PeriodSettlement>`. Read the returned option directly. Check the original Meter and Leave before returning a debit. |

The [external compiler fixture](../../server/tests/basis/relations.rs)
contains accepted uses and rejected substitutions. Run
`bash server/tests/entry/boot/contracts.sh` from the repository root.
The host and guest suites exercise the lifetime checks that cannot be
decided by the compiler.
