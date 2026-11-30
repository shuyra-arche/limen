# Flat and Cell maintenance

Flat gives a Cell disposition a sparse logical position. Its Holding identifies
that position and retains any active maintenance request and operation receiver.
Cell owns the original physical instance, admission gate, drain and access
register. Nest owns translation and the effects that must settle before it
returns a Mapping's access. Metal Allocator owns physical allocation, conversion
and refund.

## Flat modules

- `flat/mod.rs` owns logical identities, the resident Flat, and its sparse
  Holding index.
- `flat/holding.rs` owns original Holding lookup, joint protection, and ordinary
  Hold, Transfer, Select and Release. `flat/holding_request.rs` stores their
  original requests and receipts.
- `flat/maintenance/` owns the maintenance lifecycle, succession and byte
  access. `resident.rs` handles maintenance rounds for Recoverable residents.
- `flat/content/` owns Recoverable construction and roles, content decisions
  and evidence, and Candidate construction and disposition.
- `flat/conversion.rs` commits Split and Merge. `flat/retirement.rs` advances
  the accepted DELETE and its original return position.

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

## Zero, Copy and recovery

Flat and Cell recheck their independent grants at Prepare and Accept.
The Flat receiver holds a linear prepared Cell access per side. The original
mapping remains in Cell until Accept transfers it to the receiver. Copy
preflights both sides before either registration, transfer, cancellation or
settlement. Each side covers at most 4096 bytes. The ranges have equal lengths
and belong to disjoint physical Cells.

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

## Bounded storage and Turns

Zero uses at most nine locks. Copy uses at most seventeen with two disjoint
depth-four logical grants at independent positions and both physical grant
positions. Each byte grant comes from the originating Cell construction's
direct authorization. Effect recovery uses at most five locks and needs the
original Flat and Cell positions and receiver. No per-access allocation is
required.

The RV64 layout comparison uses the compiler's type-size output. Sizes are
bytes under the repository's pinned target configuration.

| Type | `44d0f217` | Current RV64 |
| --- | ---: | ---: |
| Holding | 200 | 232 |
| MaintenanceRequest | 264 | 248 |
| Zero receiver | 312 | 296 |
| Copy receiver | 600 | 568 |
| CellSlot | 592 | 432 |
| AccessStore | 176 | 168 |
| AccessRecord | 96 | 96 |

## Owned translation tables

The Metal MMU table owns stable node generations, child custody, private
preparation and original retirement. Internal MMU owns local root install
and restore, descriptor accesses, translations and hardware synchronization.
Nest owns authorized spans and Mappings and retains the original MMU use.

The dedicated Cell adapter checks the original issuer, allocation layout,
Cell slot and TableStore generation under one Turn. It publishes the
private page and its original HeldPend together. Accept consumes that
HeldPend and leaves the original Cell and its unique accepted access in the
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
Internal translation preparation uses at most four. Two-root supply publication
uses at most eight, or six when the parent table and material are shared.
Retirement retains one pending original page and allocator receipt at a time.
Supply retains at most two root publications and needs no new allocation to
finish an accepted publication.

The RV64 compiler layout is 264 bytes per `TableStore`, 200 per node,
40 per branch slot and 280 per retirement cursor, including its 256-byte
pending refund position. The Cell adapter's 160-byte prepared page and
88-byte accepted page occupy alternative states in the node. The physical
table pages and Cell slots remain independently supplied.
