# Server transition ownership

## Memory entry

The [Deck](../server/src/basis/mapping/view/map.rs) commits Map and Project
after checking the original placement and grants with the native owner.
[Pager](../server/src/basis/mapping/pager/) owns source binding, request
replay and publication of the recovery decision. [The fault continuation](../server/src/cross/continuation/fault/)
joins the Unit to that wait and settles its departure. The [memory
walkthrough](relations/memory.md) follows access ownership through return.

## Call entry

[Entry](../server/src/entry/hook/) binds a routed receiver to a trusted User
image before publication. [Cross](../server/src/cross/continuation/) runs the
continuation and joins the Unit and Room when a caller parks or leaves.
Cross handles intrinsic control locally. Funded execution accepts intrinsic
controls only. The routed receiver uses the authorized Route to select the
[contract](../server/src/units/contract.rs). Units owns the request extent,
operand decoding and provider decision. Entry copies the authorized extent
outside the Turn. The joint admission rechecks the original authority.

[Treaty](../treaty/src/routing.rs) decodes Recall, Forget and Identify and
validates the numeric span. Sequence zero still reaches the authorized
history for Poll, Wait and Forget. The [Receipt](../server/src/units/request/receipt.rs)
selects the right, reads or forgets the record, and decides whether a Wait
is still pending. [Entry](../server/src/entry/hook/call/receipt.rs) prepares
the output outside the Turn, then rechecks the current caller, authority
and decision before publishing a Park. A decision reached during that gap
keeps its phase even if the output address fails.

The [layout check](../tools/check-layout.sh) checks staged paths and source
references, including grouped imports. Cross can use its local occupancy
entry. Entry can import generic request and capture types. Concrete provider
imports and service-specific decoding belong to Units. This source check
does not resolve macros or follow arbitrary re-exports.

A successful Yield retains the exact sequence across the leave. Poll and Wait
observe it. Forget keeps its watermark and ends observation. A replay of the
retained sequence reports AlreadyPublished. A request for its immediate
successor reports Busy until Forget. Skipping a sequence is invalid.

## Recovering an ordinary request

The [Client](../client/src/call.rs) reserves its sequence locally before the
trap. Only the Route's joint Publish consumes it. Under the original authority
the exact successor may be refused with Unpublished, including Busy while the
previous result still has a return. A failed lock acquisition before that
check reports Unobserved. After the capture gap, history takes precedence
over input failure. After Publish, a lost return cannot undo the request.

For an uncertain attempt, Poll or Wait on the original Receipt. Both return
Ok with Unpublished for the exact successor without reserving a future return.
Zero and gaps remain InvalidSequence. A confirmed publication cannot revert
to an unpublished attempt. AlreadyPublished, Interrupted and failed output
delivery require recovery of the original decision. The ordinary client
assumes one coordinated publisher and the correct starting sequence.

After consuming the terminal decision, retry only Forget. Forgotten or a
validated Expired on that close ends retention for the client. Expired on an
ordinary observation cannot replace the missing decision. InspectRoute retains
the comparison or the service refusal through the same close protocol. A
refused inspection can be tried again after closure on the next sequence.
A real description mismatch prevents business work.

## Routed record and returns

[The record](../server/src/units/request/record.rs) reserves a single sequence
per Route. Submission checks replay before checking whether the Route is open.
Publication installs the request and the original return position together.

| Current record | Event and condition | Next record | What remains owed |
| --- | --- | --- | --- |
| Vacant | Open Route, exact successor and successful park | Received | Provider decision and initial return |
| Received | Immediate decision or refusal | Resolved | Deliver any retained returns |
| Received | Admit a Sign wait | Admitted | Settle the original wait and deliver returns |
| Admitted | Matching wait settles | Resolved | Deliver any retained returns |
| Resolved | Forget with outstanding returns | Returning | Only the original return positions can use the decision |
| Resolved | Forget with no outstanding return | Vacant | Keep the watermark |
| Returning | Last delivery or withdrawal | Vacant | Keep the watermark |

Recall cannot acquire a forgotten result. An observer parked before Forget
can still be settled. Shut stops new admission. Revocation and withdrawal
have separate effects on authority and return custody. An output copy error
preserves the operation phase in the [reply tag](../treaty/src/reply.rs).
The continuation reserves five words and copies only the recorded length.

### Receipt authority

The provider checks both live User bindings and their actual Cages before
publishing the pair and any independent Receipt together. Each Receipt has
its own audience, rights and revocation branch. A paired status client uses
Identify with mask 1. A separately supplied status Receipt has no Route to
compare. Its issuer supplies request correlation and `Observer::from_receipt`
retains only the handle. Neither construction reserves future access.

Poll and Wait need status authority. Only body authority permits disclosure
of result words or length. Forget requires its own right. At delivery the
provider checks the parked observer's original holding, ancestry, relation
and audience again. Revocation closes that return with Denied and leaves
the original decision and other returns intact.

## Joint admission and return

The service contract decides whether an operation waits on its caller.
The record distinguishes a prior slot still in use, Forget before a decision
and exhausted observer storage. The first two report Busy. A second pending
Wait reports Capacity without displacing the first. Only an authorized check
of the exact successor can attach Unpublished to a refusal.

The [admission code](../server/src/units/request/admission.rs) probes for
work and checks the original placement. The probe reserves nothing. When
the provider has planned its inputs, the committing Turn must still find the
same provider, Route, sequence and request. If a return remains, it must
also find the original Room placement and parked Unit continuation. Another
worker winning the race leaves no work for this probe. A placement error
leaves the request pending. A business refusal becomes a retained decision.

| Operation | Before Vacate with a parked caller | Original return withdrawn while Received | Successful admission |
| --- | --- | --- | --- |
| Submit | Busy | Recheck the Route and Unit permit | Publish the target admission and decision together |
| Interrupt | Busy | Recheck the Route, role and operands | Commit the source change or inspection with the decision |
| InspectRoute | Busy, including on a Sign Route | Recheck the Route and inspection support | Retain the description |
| Sign Wait | May arm | Reject with NotAdmitted, even if Shut also occurred | Capture an immediate outcome or publish the Tock, link and Admitted record together |

The original Unit and Cage must still qualify for independent operations.
Withdrawing one return grants no authority. A recorded Interrupt programming
round can outlive the request decision. Its controller work remains separate.

| Event | Received | Admitted Sign Wait | Resolved |
| --- | --- | --- | --- |
| Withdraw original return | Apply the operation rule above | Recover the original registration and settle cancellation | Keep the decision for Recall |
| Withdraw observer | Release only its return | Leave the waiter armed | Preserve the original return |
| Shut Route | Reject new admission with Closed, subject to the waiter rule above | Keep the registration | Keep existing Receipt rights |
| Revoke Route branch | Recheck authority before the effect | The source grant still governs settlement | Keep the independent Receipt |
| Revoke LISTEN | Recheck the grant before arming | Select cancellation on recovery | Preserve the decision |
| Forget | Busy | Busy | End new observation and keep any owed returns |

[Delivery](../server/src/units/request/delivery.rs) requires actual departure.
Under one Turn it publishes the saved result, settles the Room placement and
releases that return. Withdrawal closes the admission gate and returns
Interrupted on the original continuation. Only while a request is unresolved
does a missing original return prove withdrawal. A revoked observer can be
denied independently. Revoking the whole publication also affects Receipt
authority, and retirement must still wait for outstanding work.

The RV64 guest checks [withdrawal after a Submit decision](../server/tests/units/routed/submit.rs),
[withdrawal before Unbind](../server/tests/units/routed/interrupt.rs),
[Shut before Inspect and independent Recall](../server/tests/units/routed/recall.rs)
and [Route and LISTEN revocation after arming](../server/tests/units/routed/sign.rs).
Repeated service must leave the same result and deliver each return at most once.

## Interrupt

The [source](../server/src/units/communication/interrupt/) owns the original
pair of registrations. A successful close releases its sending position and
changes Bound to Shutting under the same Turn. Repeating close on that binding
leaves both registrations in place. A worker that already owns a batch must
return it. Recovery during shutdown cannot enqueue a new notification.

[Programming](../server/src/units/communication/interrupt/programming.rs)
records an exact binding and round. The controller owner retains the exclusive
[route](../metal/src/interrupt/treaty/route.rs) across all attempts. Round zero
publishes the route. A later round needs the previous completion, drained
delivery, a masked route and device clearance. The native execution window
uses nonblocking source access and releases the Turn before controller I/O.

| Original round | Evidence or action | Result |
| --- | --- | --- |
| Recorded | Native prerequisites unavailable | Keep the round cancellable |
| Recorded | Close wins before issue | Cancelled, with no write |
| Recorded | Acquire the sole issue window | Issuing, with one Publish or Resume |
| Issuing | Lost return or contended handback | Keep Issuing and exclude retirement |
| Issuing | Original owner proves the window cannot write again | Awaiting, or Completed if the route already confirms Open |
| Awaiting | Observe the matching enable effect | Only confirmed Open establishes Completed |
| Awaiting | Sealed shutdown finishes ordered retirement | Isolated, preserving uncertainty about original success |

After an interrupted handback, the controller owner must exclude return to the
original write before calling `issuer_stopped`. Polling `drive` cannot do this.
Confirmation never repeats an enable. A partially issued PLIC publication
that stopped before its enable word must drain through retirement.

Close drops queued software work. The active batch and the receiver's hardware
claim must each settle, in either order. Native retirement also requires the
original controller, device and gateway drain. Only a confirmed retirement
can release an attached route. In one Turn, Finalize checks both registrations,
unregisters them and transfers the exact round history. Forget releases that
history independently.

## Internal View

Nest checks the same rights transition at preparation and joint admission.
The editor translates rights and checks the original effect. Completion
checks physical evidence and consumes the admitted replacement or narrowing.

[The editor](../server/src/custody/internal/view/advance.rs) checks an active
mapping in place. Install, protect and remove borrow the native material in
its original position. An interrupted step keeps that position and its edit.
A busy acquisition can retry. Other installation or protection errors commit
the edit to removal. A later poll must carry that decision through logical
settlement. Another projection cannot take over the editing position.

## Integration

Trusted founders pass `entry::hook::user(image)` to `create_user_local` or
`create_user_local_recoverable`. Providers expose `routes()` for `open`,
`open_with_observer`, `withdraw_call` and `deliver_call`. Execution and Interrupt
deliver retained decisions directly. Sign uses `recover_call` to settle an
admitted wait before attempting delivery. Call continuation mismatches
report `unit::Error::CallState`.
The public register selectors, reply bit positions and buffer lengths stay
unchanged.

The [Host contracts](../server/tests/units/) check replay, sequence exhaustion,
shutdown and retirement. The RV64 [routed scenarios](../server/tests/units/routed/)
run inside `owned-root`. Run `view-withdrawal` for native projection settlement.
See the [verification guide](../server/tests/README.md) for the guest commands.

## Reviewing a transition

Start with the owner of the fact that changes. Identify the original object and
round, the request, its guard and the point where the change becomes visible.
A refused admission leaves the previous obligations intact. Once an effect
may have escaped, retain enough information to retry or settle that exact
effect. Check which owner can release each resource and whether a duplicate is
a replay, a no-op or stale. Capture those cases in tests using the same
operations that production uses.

For example, a hardware claim and a deferred notification can finish in
either order. A second notification can arrive while a worker owns the first
batch. Keep the claim separate from the batch, allow one coalesced successor
and retain the batch identity through close. A live worker publishes the
original batch or gives it back for retry. Shutdown cancels queued work and
still waits for the active worker and hardware completion. Retiring a route
also requires a confirmed controller return.

Yield and routed submission share only the ordering of a nonzero sequence
relative to the watermark. The Route owns closure, return reservations and
admission. Yield owns its local retained result. In particular, after Forget,
the successor of a Yield can run immediately while the successor of a routed
request can still encounter an outstanding return.

## Review of joint transitions

| Owner and operation | Commit and protected invariant | Rejection or retry to exercise |
| --- | --- | --- |
| [Unit](../server/src/basis/unit/mod.rs) ending | Begin retains execution and the original End. Finish transfers the material once after external settlement. | Repeating the same End succeeds. A different End is refused. A repeated finish returns no material. |
| [Room](../server/src/basis/room/admission/park.rs) call departure | The original Occupancy may arm before Vacate. Only Waiting can settle. Under the joint Turn delivery publishes to the Unit and enqueues once. Withdrawal closes the gate and releases admission. | Before Vacate return Busy. A stale Occupancy cannot settle the successor. |
| [Sign](../server/src/basis/sign/tock/mod.rs) resolution | One Tock retains the first decision. Source cleanup and deadline cleanup outlive the decision. | Event, timeout and cancellation compete. A late source must preserve the first decision and cannot free a linked record. |
| [Pend](../server/src/basis/pend/holding/position.rs) holding supply | Reserve consumes a fresh generation at a vacant position. Authority and original holding material have separate lifetimes. | Reject an occupied position or exhausted generation. Release the original holding even after revoke. |
| [Cage](../server/src/basis/cage/lifecycle.rs) close | Shut retains the generation and starts the close cursor once. A pending use can hold up retirement. | A second close preserves the cursor. A retired generation cannot be republished as the next one. |

Keep these rules at the existing owners. Changes to the order of joint
publication belong in the coordinating Turn. The local lifecycle alone cannot
prove that a native departure or mapping removal has completed.

## Copy delivery and proxy exit

The [queue](../server/src/basis/copy/queue/entries.rs) charges the FIFO
position and bytes at Reserve. Publish takes provenance from that reservation.
For a bound producer it records the Unit generation. For a trusted kernel
producer it records the original grant. The message key identifies the exact
attempt within that queue generation. Promotion changes only payload storage.

| Commit | Joint effect | Recovery owner |
| --- | --- | --- |
| Claim | The head becomes exclusive and the Pull slot records its generation, message and parties. The destination stays reserved. | The queue can find the original Claim without a notification. |
| Receive | The Cage installs the bytes or both handles with message and producer identity. The queue removes the head, refunds its charge and settles the Pull as Delivered. | The Cage retains the result. The Pull retains only settlement and identity evidence. |
| Cancel before Receive | Cancel the exact reserved destination or confirm its retirement. Settle the Pull as Cancelled and restore the original head without refunding it. | An open queue permits a fresh Claim. A shutting queue owns payload retirement. |
| Forget | End retention on the selected side only. | Outstanding handles and physical retirement keep their existing owners. |

The receiving owner delegates a single opaque
[CopyDelivery](../server/src/basis/cage/receive/copy.rs). A bound proxy
uses its own installed PULL through
[claim_from](../server/src/cross/message/pull.rs). Receive rechecks both
the Unit generation and that installation. Service can recover the head
after proxy exit even when another Unit still shares the same handle.
Contention leaves the original obligation in place.

If the claim return was lost, use the original [PullSlot](../server/src/basis/copy/pull.rs).
While retained, a repeat with the same queue, Unit, installation and destination
returns the original key. Changing a party conflicts. After a lost Receive
return, replay that key or read the receiver's own receipt. A stale key cannot
act on a replacement. A delivery receipt says nothing about subsequent business
processing.
