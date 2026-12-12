# Server transition ownership

## Call entry

[Entry](../server/src/entry/hook/) binds a routed receiver to a trusted User
image before publication. [Cross](../server/src/cross/continuation/) runs the
continuation and joins the Unit and Room when a caller parks or leaves.
Cross handles intrinsic control locally. Funded execution accepts intrinsic
controls only. The routed receiver uses the authorized Route to select the
[contract](../server/src/units/contract.rs). Units owns the request extent,
operand decoding and provider decision. Entry copies the authorized extent
outside the Turn. The joint admission rechecks the original authority.

A successful Yield retains the exact sequence across the leave. Poll and Wait
observe it. Forget keeps its watermark and ends observation. A replay of the
retained sequence reports AlreadyPublished. A request for its immediate
successor reports Busy until Forget. Skipping a sequence is invalid.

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

## Interrupt

The [source](../server/src/units/communication/interrupt/) owns the original
pair of registrations. A successful close releases its sending position and
changes Bound to Shutting under the same Turn. Repeating close on that binding
leaves both registrations in place. A worker that already owns a batch must
return it. Recovery during shutdown cannot enqueue a new notification.

Programming records a round before issuing controller work outside the Turn.
An unissued round can be cancelled by close. Issuing or Awaiting must recover
the same round. A terminal receipt cannot issue another write. Software
retirement requires an unprogrammed source. Native retirement requires confirmed
isolation of the original route. Both require drained delivery. Retirement
checks the original registrations, transfers history and releases the source
in one Turn. Forgetting the retained history is a separate operation.

## Internal View

[The editor](../server/src/cross/custody/internal/view/advance.rs) checks an active
mapping in place. Install, protect and remove lease the exact native effect.
Returning a pending lease preserves the edit ticket. A busy acquisition can
retry. A non-busy install or protection error requires removal on that same
ticket. A later poll must carry the removal through logical settlement.
Another projection cannot take over the editing position.

## Integration

Trusted founders pass `entry::hook::user(image)` to `create_user_local` or
`create_user_local_recoverable`. Providers expose `routes()` for `open`,
`open_with_observer` and `withdraw_call`. Provider-specific recovery stays
with the service. Call continuation mismatches report `unit::Error::CallState`.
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
| [Unit](../server/src/basis/unit/lifecycle.rs) ending | Begin retains execution and the original End. Finish transfers the material once after external settlement. | Repeating the same End succeeds. A different End is refused. A repeated finish returns no material. |
| [Room](../server/src/basis/room/admission/park.rs) call departure | The original Occupancy may arm before Vacate. Only Waiting can settle. Under the joint Turn delivery publishes to the Unit and enqueues once. Withdrawal closes the gate and releases admission. | Before Vacate return Busy. A stale Occupancy cannot settle the successor. |
| [Sign](../server/src/basis/sign/tock/mod.rs) resolution | One Tock retains the first decision. Source cleanup and deadline cleanup outlive the decision. | Event, timeout and cancellation compete. A late source must preserve the first decision and cannot free a linked record. |
| [Pend](../server/src/basis/pend/holding/position.rs) holding supply | Reserve consumes a fresh generation at a vacant position. Authority and original holding material have separate lifetimes. | Reject an occupied position or exhausted generation. Release the original holding even after revoke. |
| [Cage](../server/src/basis/cage/lifecycle.rs) close | Shut retains the generation and starts the close cursor once. A pending use can hold up retirement. | A second close preserves the cursor. A retired generation cannot be republished as the next one. |

Keep these rules at the existing owners. Changes to the order of joint
publication belong in the coordinating Turn. The local lifecycle alone cannot
prove that a native departure or mapping removal has completed.
