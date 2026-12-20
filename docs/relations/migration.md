# Rust migration for relationship owners

[Review](README.md) · [Flat](flat.md) · [Nest](nest.md) · [Operations](operations.md)

Rebuild providers and consumers together. This changes Rust source contracts
and the layout of caller-supplied storage. The Treaty operations and encodings
are unchanged. Treat opaque IDs, debug output, offsets and supply sizes as
implementation details. Do not persist them as a wire format.

## Move physical access names into `cell::grip`

Import `limen_server::basis::cell::grip`. The old names in `cell` have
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
extent and audience under that protection. In the separate Care path,
`Ticket` carries a reserved position and rights. `Work` carries the actual
mapping and Pend registration. The Cell's material location distinguishes
the two cases while the public `CarePhase::Accessing` covers both.

The change leaves `Range`, `Memo`, the generic `identity::treaty::Use`
and Pend's own registration types in their existing roles.

## Pass the original identity

| Earlier use | Current use |
| --- | --- |
| Construct a slot from a `SlotId` or read `HeldAt.flat` | Keep the returned `HeldAt`. Read `held.flat()` and `held.start`. Look up the current holding before acting on it. |
| Construct a `SlotOperation` variant | Use `hold_private`, `hold_shared`, `transfer` or `release` on `SlotOperation`. The constructor fixes the legal inputs. Only successful publication can supply a new position. |
| `NestManagement` or `CageBind` as a separate permit value | Use `NestId` or `CageId` as the permit payload. Keep the actual issued holding, parent checks and original distribution path. A public identifier cannot substitute for them. |
| `Placement` enum | Use `None` for a direct mapping and `Some(span)` for one contained in the original Span. |
| Project a recovery window by keeping a borrow of Flat | Keep the owned `RecoveryWindow` and borrow it to select a page. Retain the original Flat identity when separately needed. A `ResidentPage` still borrows the window. |
| `ContentEvidencePermit`, `permit.spec()` | Use `flat::data::Spec` directly and `spec.evidence_role()`. Continue issuing and resolving through the original receiver. Constructing the terms cannot issue evidence. |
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
- Copy and Nest re-export the same `Retirement` answer. Internal and external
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
qualified variant such as `cell::grip::Step::Found((consumer, id))` in place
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
