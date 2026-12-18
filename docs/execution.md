# Kernel Unit execution

Processor Execution keeps the machine state for each continuation in
[`continuation.rs`](../metal/src/processor/execution/continuation.rs).
The [dispatcher](../metal/src/processor/execution/dispatcher/mod.rs)
tracks the local handoff for the occupancy issued by Room. The selected
native ISA owns its ABI save shape, full asynchronous frame, switch/restore
instructions, runtime entry and terminal prefix in one subtree. A runtime
return shares the original retention and dispatcher projection sequence;
only the native frame knows how to restore or project machine registers.
`start_dispatcher` binds the permanent dispatcher stack, independently of
runtime Trap installation. The common RuntimeTrap owns the fixed handler and
exclusive claim; its scoped native installation contract supplies original
qualification, writes and actual readback before local publication. Each ISA
owns runtime material, installation and native capture in the same subtree.
x86 uses the common descriptor encoders for terminal and runtime gates, and
its original SIPI launch GDT/selector stays with the local Executor startup
record instead of the replacement runtime tables.

## Following a Unit across a switch

The RV64 Image binds one [native pair](../metal/src/processor/execution/transfer.rs)
through [ExecutionSet](../metal/src/processor/execution/riscv64/mod.rs).
The slots hold 14 words for `Saved` and 36 for the provider's full
`Execution::Capture` frame. Binding checks size and alignment. Only that
provider may interpret the slots. The common runtime's `Capture` event
borrows the frame for one handler call. The Unit can retain the original
machine state after the borrow ends.

* **Ordinary Yield.** Server chooses an admitted Unit and owns its Room
  occupancy. With no retained capture the Unit supplies its ordinary
  `Saved`. [RV64 switching](../metal/riscv64/standard/src/processor/execution/cooperative.rs)
  saves the outgoing return address, stack pointer and s0–s11, then loads
  the incoming set. GP and TP stay local to the executing Hart. Back on the
  dispatcher stack, Metal issues the leave receipt. Room matches it to the
  occupancy before requeueing the Unit. A later dispatch returns from the
  suspended call. At end, Server retires the continuation before returning
  the stack.
* **Timer preemption.** The [RV64 vector](../metal/riscv64/standard/src/processor/execution/irq.rs)
  saves integer registers, PC and status on the admitted IRQ stack.
  With an active extension Window, the [native segment](../metal/riscv64/standard/src/processor/execution/segment.rs)
  preserves the interrupted state in its owning Image before the handler.
  For the current occupancy, the [handler](../metal/src/processor/execution/runtime/capture.rs)
  can select one return with a matching timer receipt and an interrupted
  PC inside the authorized span. A declined interrupt resumes in place.
  On accepted preemption, completion retains the original frame before
  projecting the dispatcher onto the live frame. After leave settlement the
  [recovery check](../metal/src/processor/execution/dispatcher/window.rs)
  requires the original processor, interrupt origin and valid PC. Entry
  consumes the held frame once. [Native return](../metal/riscv64/standard/src/processor/execution/continuation.rs)
  restores the admitted state before `sret`.

A supervisor page fault requires a separate selection. Without one, the
native fault takes the terminal path. Retry checks the original processor,
installed context and fault PC. A User fault keeps the actual User frame
on the supervisor stack and requires the exact retained report to release
the supervisor continuation. Neither fault can enter by timer recovery.

Previously the dispatcher reached into the Unit's save area via a separate
context module. The continuation now supplies a single-use entry to the
dispatcher. This also removes the forwarding call from `Suspension::resume`
to the dispatcher context. Return selection and completion stay with the
capture, including the order of retention and projection. Each RV64 round
trip used to require checking two register lists. Ordinary switching now
defines both directions together. The vector and frame return share the
[full register map](../metal/riscv64/standard/src/processor/execution/layout.rs)
with explicit ordering for SP and the scratch register t0.

The [independent Processor images](../verify/processor/README.md) exercise
the selected provider and its consumers. The [Server tests](../server/tests/README.md)
cover settlement, migration and recovery in the final kernel guests.

## Provisioning

The trusted image transfers the `InitialEntry` from `Boot::take_major()` to
`cross::participation::establishment::establish` and receives the Unit pool, Room and
dispatcher set as independent values. It supplies resident Unit records
and two 16 KiB Unit stacks by default. `establish_with_stacks` accepts a
nonempty `Stacks<N>` supply independently of record or Room capacity. Each
claim removes one stack from the free list, and FinishEnd returns it after
the original continuation retires. Room takes independent admission slots in
`room::Admissions<N>` and participation in `room::Participants<N>`.
Processor holds machine continuations and dispatcher stacks in the
separately supplied `processor::treaty::Dispatchers`.
Unit owns each exclusive stack lease until its continuation has retired.
RV64 uses Bare translation and integer continuations. The UEFI profiles
validate their respective native save shapes before entry.

On rejection, `EstablishFailure::major` returns the original `InitialEntry`
alongside the unused storage for retry. The image retains its Terminal for
dispatch and uses a `processor::treaty::LaunchRecord` for each secondary
processor. An uncertain wake retains the record and its original supplies.

Establishment requires an ordinary major Executor with a fixed Turn node
supply. The Direct profile allows Cage and needs three nodes. The Deck
profile also retains Nest and needs four. The terminal commit uses one node
each for Unit, Room and each retained binding owner. The original major can settle
dormant and Ending Units before any Room participation. This profile keeps
the major Executor and its supply resident for the lifetime of the Room.
Ordinary and funded attachment require the same minimum from each worker.

`finish_end` uses two distinct Turn nodes for Unit and Room, three with
either Nest or Cage, and four with both. Its initial Unit lookup finishes
before the joint commit. That commit returns the original native continuation,
stack and any bindings in one operation. No new stack or record is needed for
recovery. Closing a Room participation leaves the Executor and its settlement
supply resident.

With `nightly-2026-11-25`, the RV64 compiler reports 752 bytes for
`UnitRecord<KernelBinding>`, 208 bytes for `Room`, 216 bytes for a participant
entry before its index link and 96 bytes per prepaid `Option<PeriodSettlement>`.
A 216-byte `PreparedFund` owns the original supplies until attachment
commits. Each stack position pays separately for the 16 KiB stack, its
machine continuation and the free-list entry. These sizes describe the
compiler layout of this build. Actual stack use requires separate measurement.

## Dispatcher entry and attachment

[Dispatcher supply](../metal/src/processor/execution/dispatcher/supply.rs)
selects which processor can claim a stack. The Server supplies slot zero
independently and calls `supply_minor` for each peer before any wake.
`prepare_runtime` checks that the stacks are complete and disjoint, every
slot has a panic stack and only the peers have launch records. It pins slot
zero to the actual boot processor. Independent sets created outside this
handoff can also offer unpinned stacks.

| Entry | Condition for claiming the slot |
| --- | --- |
| Independent | An available independent stack when no peer launch matches |
| Boot | The processor bound to slot zero during preparation |
| Peer | The original launch is Ready, the processor matches and the current stack pointer is within its stack |

A matching peer can claim only its own slot. If that reservation fails,
entry reports `Capacity`. The live stack pointer can match at most one
launch because `Dispatchers::bind` requires disjoint extents.

On RV64, `DispatchSet::on_mapped_minor` also requires the masked integer
profile and the original mapped root to match the current native controls.
The direct entry path can use this qualification before binding. The Server
checks it again when selecting the attachment path. The local binding stores
only the set identity and slot, so it cannot prove which root was published.
The original `LaunchRecord` stays resident. The
[Server launch directory](../server/src/entry/boot/minor.rs) continues to
track arrival and release through uncertain delivery.

After trusted entry the image calls `DispatchSet::run` with its resident
`RuntimeEntry`. Processor binds one machine record to the current Executor
and transfers to that record's dispatcher stack. The entry's input stays in
its own permanent storage. The image settles or transfers obligations of the
abandoned frames before switching. Any firmware borrows or outstanding
machine effects retain their own retirement conditions.

All three Server profiles supply a separate 64 KiB dispatcher stack per
processor. On RV64 with `nightly-2026-11-25`, the compiler reports 688 bytes
for `Dispatcher<Occupancy>`, including 352 bytes of accounting state. These
sizes exclude the stack and describe this build only.

The callback calls `cross::participation::attach` with the matching Room and
dispatcher set from the dispatcher stack to publish Room participation.
Ordinary execution locates the record by its processor-local binding and
checks the supplied stack extent. Startup roles do not select Units.
Only an attached Executor can receive an occupancy.
Room retains the original Unit and dispatcher scope identities established
at provisioning. Operations using either scope verify that identity.
Duplicate and exhausted stack requests fail before publishing a binding.

Trusted Unit entries must fit their stack and preserve the selected supervisor
execution profile. `create` pins the Unit to its creating processor.
Its ordinary entry returns control by yielding, waiting or finishing.
`create_preemptible` registers a fixed-local Direct entry and one half-open
range of resident instruction addresses. The caller must establish that the
Unit can safely leave at every reachable instruction in that range. This
includes the interrupted stack, live borrows and any outstanding cleanup.
`create_migratable` admits a trusted cooperative entry that can resume on
any compatible attached processor after yielding its processor-local resources.
The fixed-local profile uses `create_local` to bind each Unit to an exact
installed Nest and optional Cage. Dispatch rechecks that Unit’s original
Nest before admitting an occupancy. The matching End returns its reference.

On RV64 a trusted image can instead use `create_migratable_in_deck` for
ordinary integer cooperative execution on two named processors. The original
Deck must be installed on the creator, and the second processor must have an
exact live Peer published from that same Deck. The Unit retains its original
Seat, Deck and stack. Each executor admits a fresh peer and native
qualification for the current occupancy, and restores its own predecessor
before Room can settle Leave and make the Unit Ready again. Delegated BindUnit
remains fixed-local. This profile supports Yield and End, not Wait, fault
recovery, Fund or interrupt preemption.

Ordinary `enter` checks the installed trap and native execution profile
before occupying a Unit with a registered span. If that check fails, the
Unit stays Ready and the caller receives `Unsupported`. On the current
RV64 Direct profile, individual interrupt sources other than the supervisor
timer must be masked at entry.

The resident dispatcher calls `cross::execution::schedule` with its
WaitSet, Sign, reminder and desired dispatch deadline. Each pass services
bounded Tock work. If Room has a compatible Ready Unit, it programs the
earlier of the scheduling and Sign deadlines on the original reminder.
The caller releases its timer borrow before ordinary `enter`. If the queue
is empty, the scheduling deadline is omitted. The caller keeps the native
timer and notification routes available and rechecks the returned
`IdleObservation` at its platform's sleep boundary. A physical expiry
still owed must reach the original receiver before the next comparison.

On an accepted timer IRQ, `DispatchSet::preempt` checks the actual
occupancy and interrupted PC. A registered Unit whose PC missed the span
returns the live receipt to its receiver. The original receiver uses
`retry_interrupt` with a positive interval and the earliest Sign deadline
observed for the dispatch. A future wait still limits that comparison. A
due wait retains its Sign registration until ordinary service can run.
The IRQ never acquires a Unit, Room or Sign Turn. A failed native rearm
retains its hardware state. The platform must handle that failure before
depending on this timer for another scheduling opportunity.

When the PC is in range, native return saves the Unit's complete frame.
The dispatcher resumes on its own stack and settles the exact occupancy.
The Unit joins the tail of the same Ready queue used by `Current::yield_now`.
An already-ready compatible peer runs ahead of it, and its next dispatch
restores the interrupted instruction on the original processor. The
timer owner chooses the interval. A dispatch-latency guarantee would also
need bounds for time spent outside the permitted span, interrupt masking
and native delivery. Cooperative entry remains available for tests that
need a specific handoff order.

A real machine departure can precede the Room decision. Until settlement,
the original occupancy still belongs to the dispatcher. For a registered
ordinary suspension, `stop_preempted_with_permit` checks the original
processor, occupancy and STOP grant. The caller must also prove the
interrupted stack can be retired. Before Vacate the dispatcher consumes
the original stopped receipt. After Vacate it can stop only the immediately
following Ready generation while the captured frame remains suspended.
A later cooperative Yield cannot reuse that evidence.

The published Unit holds an optional pair of the original Seat and the
sealed native source position. The Seat supplies the exact Deck for both
dispatch and final release. Publication checks that the prepared Seat
belongs to the native binding's Deck. Neither half can change during the
Unit's lifetime. The same source on the same Deck can be issued again,
so its storage and generation remain part of the binding. A public Link
observation cannot construct this pair. Dispatch revalidates both the
original logical relationship and the actual machine state under joint
protection after any snapshot.

With no Seat the trusted entry retains its resident code, stack and
machine profile obligations for direct execution. Cage custody and
optional native segment supply remain independent relationships.

### Staged Kernel creation

A platform supplies a resident `creation::CreateSlot` for each simultaneous
request or unacknowledged receipt. `prepare_unit` reserves an actual record,
continuation stack, optional Cage and original Deck membership. A Fresh Cage
remains private through preparation. Existing Cage and Deck bindings retain
their original generations. `Current::prepare_delegated_child` captures the
creator from the running occupancy and accepts the applicable Cage, Deck
and supervisor permissions. Publication rechecks those permissions and the
admission gates.

A successful Unit reservation consumes the exact next 64-bit generation
before publication. Failure to claim material does not consume a generation;
cancellation returns the original private material but never rolls the
generation back. Settling the final generation permanently retires its slot,
even if it was never published. Founding INSPECT preflight distinguishes the
next free candidate from an already reserved identity; neither is a live Unit.

The accepted history owns both its immutable original request and its current
Prepared, Published or Cancelled stage. An empty slot has no accepted history.
Stage changes leave the larger request in resident storage. Immediate trusted
creation shares the Unit, Cage and Deck material publication and return
rules; its uninterrupted joint Turn does not need a request slot or temporary
Existing Cage borrow.

`publish_unit` makes the child, direct edge, selected bindings, promised
initial grants and creation receipt visible together. A failed publish returns
the processing credential. `cancel_unit` returns the unpublished material.
The owner of the original key can take over a pending request. Recall of a
published key returns its original result even after the child has been reaped.
Acknowledging the creation receipt retires that request round. Each receiving
Cage prepays its complete ordered receive group with `UnitReceivers::reserve`.
Each grant names its exact position in that group. Construction requires all
positions and publishes their holdings and the group's receipt in the same
Turn as the Unit. The Cage can recall or forget that receipt independently of
the creation history. Forgetting the group leaves the installed holdings
available to their owners until release or Cage retirement.

An issuer that appoints a branch with
`UnitGrant::revocable` keeps a private receipt for its revoker. Publication
deposits that endpoint in the original founding record. The issuer can collect
it once, including after acknowledgment of the creation request.

## Dispatch and settlement

Room's `submit` establishes one admission and returns its `AdmissionId`.
Trusted entry can create and submit a Unit before any Executor attaches.
Ready retains its original affinity until a compatible participant is available.
Room links Ready entries in submission order. The dispatcher scans for the
first compatible entry. Once it knows the slot, taking it out of the queue
also preserves the order of the other entries. When preparation releases
Room's Turn, the nomination identifies the Unit, admission, processor,
participation round and next occupancy. The dispatcher must still find that
same nomination before committing the occupancy. A withdrawal and resubmission
of the same Unit requires fresh preparation. A funded retry keeps an already
programmed timer under its original owner and leaves the budget available. Metal enters through the Unit's
stack and saves its integer continuation at the call boundary on Yield.
A normal return from the Unit's entry records its sole end value. The terminal
handoff returns to the dispatcher and the Unit's continuation is no longer
eligible to run. A successful Yield returns `Ok(())` when a later dispatch
resumes the Unit. Metal issues the leave receipt after the dispatcher resumes
on its own stack. The dispatcher observes its stopped occupancy with
`DispatchSet::pending_leave` and accepts native stop through
`DispatchSet::request_stop`. Room matches the private Metal receipt to the exact current
occupancy before making the Unit ready again or releasing the admission.

`enter_recoverable` admits a fixed-local Unit only when its caller can
prove that every instruction in the supplied native span is safe to suspend.
The original timer receiver can then return the exact asynchronous frame to
the dispatcher and retain it as the Unit's continuation. After the matching
Leave is settled, Room makes that Unit Ready; the next compatible Ready Unit
can run before the suspended frame is admitted again with the same span.
This is controlled local preemption, not a general time slice for arbitrary
Rust code: the caller owns timer coverage and reception, and the span must not
cross live guards, synchronization participation, borrowed machine controls
or unfinished cleanup. `yield_now` remains the explicit cooperative handoff;
both paths use the same Room placement and Leave settlement.

The private receipt is replayable evidence: Metal retains the original
`Stopped` record until settlement succeeds. A failed acquire or stale
occupancy does not consume that record. The same protected commit updates
Room's placement and clears the original machine receipt. Admission, occupancy and
participation sequences never wrap. A subsequent attachment can reuse a
participant slot with a fresh round.

Unit and Room each own a Turn. Admission and settlement acquire both
in canonical order. Unit-only and Room-only operations acquire their own Turn. Metal rejects a switch while the processor has
active synchronization participation. The acquisition ends its
borrows, settles all queue nodes and restores the original interrupt state
before a continuation can be entered or handed off.

A yielded continuation becomes available to another compatible processor only
after settlement. An Ending Unit keeps its binding until the
admission is released. `finish_end` clears and returns the stack before the
Ended result becomes visible. Its Unit identity and result persist until
`Pool::reap` releases the identity slot. The Unit pool also provides
lifecycle and original Nest and Cage observations while the binding remains.
A replacement can reuse an available
stack while a prior result remains observable.

### Direct supervision

A trusted platform can appoint a supervisor with `create_supervised`. From
a running Direct Unit, `Current::create_child` records the actual creator and
an optional supervisor. The pool checks that both are Live and installs the
child and its direct edge together. Each record includes one member slot.
Before establishment the image can give a supervisor record a larger quota
with `supply_members` and resident `MemberStorage<N>`. The storage stays with
the record slot across generations. The supplied red-black index charges one
position per direct edge and releases it when that child reaches Ended.

A supervisor can reach Ended and return its stack while its children run.
`member` returns its first outstanding child. `members` copies up to 32
ordered identities after an exclusive cursor and reports whether another
member exists. Each call samples the current edges. A removed child's cursor
remains usable, and a new generation is a different key. `reap` returns
`MembersRemaining` until the final direct edge clears. `drained` also
requires the supervisor's member admission to be closed. Creator provenance
remains readable by value after the creator is reaped.

### Control and observation

The trusted pool can issue independent `SUBMIT`, `STOP`, `INSPECT`, member
query and member admission rights. The checked operations accept a direct
holding or a local handle in the caller's Cage. At commit they validate the
holding, its ancestor chain, the requested right and its original target.
Sharing or moving an `INSPECT` holding carries the same claim on the terminal
record. The last release or ancestor revocation permits collection once
accepted observations and direct edges settle. Control rights alone retain
no result. Every new result query checks its own authority.

Each record retains up to four independent `INSPECT` branches by default.
Before establishment, `UnitRecord::supply_inspection` can install resident
`InspectionStorage<N>` with its own capacity. This quota is independent of
member slots, accepted observers and the four grants permitted in one initial
issue bundle. Creation preflights all promised initial `INSPECT` positions
before reserving material and rechecks them at publication. Grant collection
visits the supplied positions with constant temporary storage.

`Current::wait_any` observes a Unit through `WaitSource::Unit` and its exact
`INSPECT` holding. An already Ended subject returns an event immediately.
A parked observation retains the subject and its Pend registration until that
source duty settles. The Tock delivers the winner after all source duties and
the waiting Unit's actual departure. Use `service_waits` or the original
`service_wait_deadlines` for a finite wait. The subject Unit keeps the End,
and a subsequent query still requires live `INSPECT` authority. The default
slot accepts one observer per subject. Before
establishment `UnitRecord::supply_observers` installs a larger prepaid quota.
Concurrent observers have separate registrations and Tocks.

`WaitSource::Pend` observes the exact local Shut of a branch through an
independently issued `ShutPermit`. Ancestor closure already blocks new uses,
and the target satisfies this condition when it commits its own Shut. A live
observer grant can observe an already shut target generation. Once a wait is
accepted, its registration retains that generation through source settlement.
The target's revocation sweep can finish while that observation remains. If
the observer grant is revoked first, cancellation can win the same Tock.

`WaitSource::CopyPush` checks the original queue's current byte budget and
reusable reservation position for the requested length. It requires PUSH
and leaves the later reservation to the producer. It can share the original
Copy wait supply with a PULL observation of the same queue. Arm preflights
distinct Pend use positions when more than one member uses the same branch,
and releases all private reservations if the combined Arm fails.

`WaitSource::NestAccessible` checks an exact View and revision with
INSPECT on its Deck. Event requires the native provider's committed
Active revision and a joint recheck of its original Nest, Cell, Span,
qualification and continuous grants. An Installing or Protecting revision
remains pending. The original owner advances native work. A revision that
leaves the selected condition before observation can yield SourceShut.

`WaitSource::NestRecovery` checks INSPECT on the request's original Deck.
Both Published and Cancelled are terminal decisions and yield Event. Read
the decision by its original attempt. A retry closes observation of the
superseded attempt, and acknowledging the result can release its position
after the original observation duties finish. Published and Accessible
have separate completion points.

`WaitSource::FlatSlot` and `WaitSource::FlatMaintenance` observe a receipt
by its exact request identity. Canceling an unfinished request still succeeds
while it is observed, and the original position stays reserved until those
observers settle. A terminal receipt remains available to its original
reader while observations settle. Receipt acknowledgment is independent of
the waiting Unit's native departure.

`WaitSource::CellQuiescent` observes the Slot's original Cell, maintenance
round and synchronization boundary. The boundary is initial quiescence or
quiescence after one exact exception access. Reopening, changing rounds or
passing that boundary closes the condition. Obtaining a maintenance access
still uses the original authority and rechecks the phase.

An ordinary Kernel entry can be stopped before first entry. A trusted creator
can opt into stop at cooperative suspension with `create_stoppable` or
`KernelStart::stoppable` when the entry's stack can safely be abandoned at
those points. Selecting Stop closes execution admission. The occupied Unit
still owes its actual machine leave, and each parked wait uses its original
source and Room to settle. Inspection reports the selected result only after
FinishEnd. Every target represents a faulted Unit with the same normalized
cause and recovery reason. RV64 supplies native page-fault capture. Its
dispatcher retains the interrupted instruction, address and translation
state. Recovery requires the original departure and a match against the
currently installed translation on the reporting processor.

### Closing an ordinary participation

`Room::begin_detach` takes the exact round from `local_participation` or
`Occupancy::participation`, closes new dispatches and returns the remaining
occupancy, if any. The existing Unit keeps its leave destination.
`Room::detach` runs on the original dispatcher after the native receipt and
Room occupancy have settled. Reattachment rechecks the Executor and issues
a new round. A late detach for the former round returns `Gone`.
The funded profile retains its participant, meter and comparator.

## Idle dispatch

An attached dispatcher calls `Room::observe_idle` in ordinary execution
to check the compatible Ready queue under Room's Turn. If the queue is empty,
the returned observation can check for another Ready publication with one
atomic read during the native wait. A publication for a different dispatcher
may also request a recheck. A saturated revision always requests a recheck.
The native return leads back to Room to choose and occupy an actual Unit.

The caller must keep an effective wake path to the dispatcher until the wait
returns. The publisher commits Ready before issuing a native notification.
The resident dispatch scenarios have the major submit before its own
attachment and notify the minor through the original SBI, GIC, or xAPIC
route. The minor attaches on its permanent dispatcher stack, acknowledges
the IRQ and runs the Unit from the same Room.

## Local deadline waits

A fixed-processor Kernel Unit can use `Current::wait_until` with the local
Sign and a deadline from its exact Chrono clock. Reached deadlines complete
inside the original occupancy. A future deadline publishes one deadline registration
and the matching Room leave destination under the joint Turn. The
dispatcher must consume the original native leave before a timed-out registration
can return that Unit to Ready.

The resident dispatcher calls `cross::execution::service_deadlines` with a
comparator dedicated to this Sign. The service uses a fresh same-clock
sample and bounded Scheduled and Due work. It advances a still-live
comparison to an earlier target and confirms outstanding native effects
before using a new comparison. An expired comparison stays asserted until
its native receiver can acquire and complete the interrupt. Sign retains
any Due work that still owes the exact machine leave. This local
configuration takes deadline publications from Units fixed to the same
processor.

This is the original Room established by consuming the one-shot Major;
the current construction interface does not admit a second Room on that
Executor. Sign itself stores the clock and exact waiting targets, not a
multi-Room routing table. Any future independent Room admission must also
establish how every accepted wait reaches its original settlement owner.

## Direct source waits

A resident dispatcher supplies a `WaitSet<C, M>` for up to `C` concurrent
waits with up to `M` source positions per wait. Use `Current::wait_any` for
one source or a group. A trusted Tick uses `WaitSource::Tick`. A raised Tick
yields `Event` immediately and remains raised until `lower`; repeated raises
coalesce. A quiet Tick needs a free registration and a closed Tick yields
`SourceShut`. A Copy receiver supplies `WaitSource::Copy` with the exact
queue generation, its local wait supply and a PULL holding. Observing an
event leaves the message in the queue.

`service_waits` visits source registrations in rotation within the supplied
budget. A Tick must still be raised when service selects its Event. Once
selected, the winner survives subsequent source changes. Room delivers the
result to the original continuation after the source obligations and the
matching native leave settle. For a single Tick or Copy PULL the source retains
its accepted registration until that leave. The dispatcher can service the
set after a notification or poll it periodically.

`Room::withdraw_unstarted` releases a Ready admission before its first
occupancy. For an ordinary cooperative Unit, `withdraw_ready` also accepts a
yielded stack after the dispatcher settles the exact leave. Direct and
Deck-bound Units retain the same stack across resubmission. A Deck-bound
Unit also retains its Seat and any Cage binding. Its next dispatch
rechecks the original memory environment, including Fixed projection
qualification where applicable. An active extension lease, an RV64 fault
binding or an asynchronously suspended native frame precludes this withdrawal.
The ordinary dormant-stop operation returns `Busy` for a retained stack,
including after withdrawal of a later admission. A caller holding the
Unit's STOP grant can end a withdrawn cooperative continuation when its
entry contract permits retirement at that suspension point.
`withdraw_wait` closes an admission parked on the supplied set and selects
Cancelled if the wait is still armed. Submitting the Unit after settlement
issues a new admission, and the resumed wait returns the original outcome
once. A platform that may safely abandon the parked continuation can use
`stop_wait`. The Unit stays Ending until the actual leave and settlement
release its admission.

A fixed-local ordinary Unit can pass its clock's absolute deadline to
`Current::wait_any_until`. Arm checks for SourceShut, Event, then TimedOut
under the same protection. A future deadline registers the Tock in the Sign
deadline heap alongside its source registrations. Either can win after Arm.
Cleanup removes the heap or Due entry before the Unit resumes.

The resident dispatcher calls `service_wait_deadlines` with the paired set,
Sign and dedicated comparator. Supply Turn nodes for Unit, Room, the set,
Sign and the owners of the sources and grant chains being armed. The same
comparator services pure deadlines and the finite waits of the paired set.
The pair remains bound until the last finite wait delivers its result or
its Ending Unit discards it. Keep servicing outstanding native interrupts
after an event or cancellation wins. Each pass bounds expiry discovery, Due
attempts and delivery. `Recheck` requests another pass.

## Pend-authorized Tick operations

Supply `TickGrants<G>` to `Tick::with_grants`, then call `create_tick` to
publish a fresh `TickId` and its first installed grant together. This
constructor supplies vacant storage.
Publication installs a quiet level with the new generation. The published
source then transitions through `Quiet`, `Raised` and `Shutting`, while
retirement returns it to vacant storage only after its grants and waits
have settled. The trusted or managed source policy remains fixed.

Each new branch created by `derive_permit` can keep or narrow the original
`LISTEN`, `RAISE` and `LOWER` rights. Each branch costs one of the G
grant positions. Sharing or transferring a holding to a direct receiver
or a Cage uses the same branch. The Tick checks its exact generation and
the full authorization chain at every new operation.

The joint notification and grant operations return `cross::sign::Error`,
which preserves source-discovery, Tick, Pend and destination Cage failures.
Insufficient Sign rights return `Rights`. Cooperative waits keep their
`cross::execution::Error` boundary because they also admit Unit and Room
state; a denied LISTEN right is reported there as `Denied`.

A listener supplies `WaitSource::Listen` to `wait_any` or `wait_any_until`
with a direct holding or its current Cage source and handle. Once the wait
parks, the Tick keeps a Pend use for that branch. Releasing the original
handle leaves this use in place. Revoking its branch or an ancestor permits
cancellation and prevents a later Event or SourceShut from winning. An
absolute deadline can still win if it commits first. Room delivers the
selected outcome once the Unit has left the processor and the registrations
have settled.

Schedule periodic `service_waits` calls for an untimed set, or
`service_wait_deadlines` with its paired clock while a finite wait is
outstanding. A quiet Tick can have a revoked listener or a newly exhausted
grant even when no notification arrives. Each pass checks a bounded number
of branches. When the last branch loses all external holdings or has a
revoked ancestor, collection closes the Tick. A still-authorized listener
can then receive `SourceShut`. The owner can also advance the grant index
through `collect_grants`. Once all waits settle, `retire_tick` makes the
slot available for another `create_tick`, which issues a new generation.

## RV64 terminal stop

A trusted Kernel Unit may admit a native code span for terminal stop
within its current occupancy. The entire interrupted continuation must
be safe to discard at every instruction in the span. Any live obligations
must already be settled or owned by an independent resident record.

The timer Hook can request terminal stop using the original capture
after the bound timer has accepted its expired comparison. The machine
checks the exact local occupancy and the interrupted continuation against
the admitted span. At final return it restores the dispatcher's saved
integer continuation with supervisor interrupts masked. The dispatcher
publishes a machine leave receipt after it resumes on its own stack.

Room settles the original admission and the Unit's cancellation in one
Turn after receiving that receipt. The Unit's stack becomes reusable
through the ordinary end and reap path.

## Arm timer recovery

[LocalTimer](../metal/aarch64/src/interrupt/internal/timer/local.rs) holds the
original comparator and CPU Interface exclusively. A single
[decision](../metal/aarch64/src/interrupt/internal/timer/recovery.rs) identifies
which one can progress. While masking is unconfirmed, the comparator reads
back its original control. Once it stops, an outstanding GIC claim alone
still reports `Clearing`. The stopped PPI must match that claim before
completion. In split mode, a completed priority drop leaves only deactivation
to issue. Recovery neither reads IAR again nor creates a new timer receipt.

A live comparison or pending replacement cannot clear a retained claim.
The original clock qualifies each request, even if another admitted counter
reports the same frequency on the same processor.

## Native terminal stop

The original accepted timer receipt retains the actual IRQ capture. All
three native profiles qualify the same Occupancy and authorized half-open
instruction span before requesting a terminal native return. The Arm timer
first claims the actual GIC PPI, verifies the enabled pending comparison,
stops its producer, and completes that exact claim. AArch64 restores the
dispatcher ABI integers, SP_EL1, base FP/SIMD state and masked EL1h return;
SP_EL0 remains the independent permanent IRQ stack. On x86_64, the exact
leased one-shot APIC countdown must have expired in its confirmed native
configuration and the actual ISR/EOI must settle without another pending
vector. This receipt is not evidence of the reference deadline. Native
IRETQ restores the original dispatcher ABI and its base x87/SSE image.
A stale Occupancy or out-of-span instruction leaves the original frame
unchanged. Only the
restored dispatcher publishes the departure, and Room closes the original
Unit on Vacate.

A covered, fixed-local recoverable entry also permits preserving the
complete interrupted frame of the original Unit. Arm retains all X0–X30,
SP_EL1, ELR/SPSR, FPCR/FPSR and Q0–Q31, together with the original
processor identity. Both native IRQ return and resumed suspension use
the same assembly frame restore; the independent IRQ stack is restored
before returning. For a suspension from `enter_recoverable`, a new recoverable
occupancy must qualify the saved processor and instruction again. The
dispatcher settles the previous Leave to Ready before resuming the Unit.
x86_64 retains the integer slots, RIP, RSP, selectors, RFLAGS and the
complete aligned base FXSAVE image. Both IRQ return and retained-frame
resume use the same call-free IRETQ restore, without placing a call
frame on the interrupted Unit stack.
The trusted dispatcher supplies real timer coverage for each such entry.
This operation is not a Fund or a timing certificate. Arm and x86_64
funded execution still require separately qualified comparator/receiver
admission and bounded entry/stop profiles. The calibrated APIC reminder
cannot by itself supply an absolute budget stop bound.

## Stop-capable absolute comparators

StopTimer extends the unsafe AbsoluteTimer contract with the original Clock,
live receipt reception and idle settlement. It does not certify an
absolute stop bound. RV64 can close an idle business request by clearing
its comparator. An Arm LocalTimer holds the original VirtualTimer and the
exclusive CPU Interface borrow, prepares the exact quiet PPI on each new
arm and completes the original claim before another arm. Rechecking an
already Ready input does not repeat its enable write. Native group, enable,
priority and running-priority qualification are checked before arm; a
masked priority refuses programming. An earlier live Arm comparison is
retained when no business obligation remains until its actual IRQ is
received, not converted to a fictitious successful clear. Ordinary native
execution fixtures and RV64 Fund use these same production contracts.
A StopTimer additionally revalidates the actual native comparison and
receive path at covered entry. The resident [StopSource](../metal/src/interrupt/treaty/source.rs)
adapter requires a conversion into `StopFailure`, which preserves the original
typed native diagnostic by value. [Fund](../server/src/cross/participation/funded.rs)
borrows a `dyn StopTimer<Failure = StopFailure>` and propagates errors
through `FundError::Timer`; it does not interpret architecture variants.
An independent provider implements `From<ProviderFailure> for StopFailure`
using `StopFailure::new`. Existing RV64, Arm and x86 conversions remain.
`native::<ProviderFailure>()` returns a copy only for the exact original
type. Equality also checks that type, and Debug preserves its name and value.

The StopTimer boundary reserves 24 bytes aligned to 8 for a Copy, Eq, Debug,
Send, Sync and `'static` diagnostic. The existing native errors and a new
provider error containing a channel and generation fit this budget. The
constructor rejects larger or over-aligned values at code generation instead
of truncating them. On the pinned 64-bit Host toolchain, StopFailure grows
from 16 to 32 bytes including its operation table pointer. This is a bounded
per-value representation cost, not a hardware or timing claim. The static
operation table and monomorphized code for each native type are additional;
they are not included in this value size. Existing enum constructors and
patterns must migrate to From/new and native::<F>(); Debug formatting also
changes. This internal Rust layout is not a stable ABI. A larger diagnostic must
remain with its typed owner and expose a meaningful bounded diagnostic for
this boundary; no raw pointer or global error registry is introduced.

The copied diagnostic never owns a comparator, pending write or native claim.
Those remain in the original T held by StopSource. `into_inner` moves that
same T back to its caller without clearing or settling anything, so recovery
still observes the original effect and must not repeat an issued write.
Fund detachment retains its existing settled-state checks and returns the
original comparator borrow. RV64 and Arm supply real
absolute stop sources. An x86_64 DeadlineTimer uses the original admitted
TSC and local APIC deadline MSR. The TSC nominal frequency can come from
the complete architectural ratio or the actual KVM timing leaf in kHz,
qualified by its hypervisor signature and the original invariant TSC.
Conflicting descriptions are rejected; neither source certifies a
physical timing envelope. Entry coverage checks the confirmed live
absolute value, LVT, local vector and native priority; an actual expiry,
original reception and confirmed EOI with no remaining vector supply the
stop receipt. The comparison automatically disarms, and earlier outstanding
requests are retained until reception. The q35 TCG test profile lacks both
TSC-deadline and the invariant TSC frequency admission; its relative
reminder remains ineligible for Fund. Positive TSC-deadline execution and
physical timing bounds require a separately qualified target.

## Funded execution

A trusted platform prepares the original schedule, period storage and
local comparator for funded attachment. Rejected attachment returns
the linear preparation. Successful attachment moves the Schedule and
the empty window array into Room and the comparator, LocalTiming and StopBounds
into the original Metal dispatcher. Room derives a FundId from the
original Room scope and its one-shot Participation. The Unit queue and
Current retain that typed FundId. The IRQ receiver uses the dispatcher
and its actual comparator and Occupancy.

A funded Unit is pinned to that participant and enters only with a
Charge against its current Period. The funded participant has exactly
one active Occupancy, and the Schedule fixes its ceiling for the whole
attachment. Room debits that ceiling while establishing the pair. It
cannot advance the Period or return the supply while the pair is active.
The exact pair and ceiling therefore identify the outstanding debit. A
second saved Occupancy in every window would have no independent writer.

The caller supplies a nonempty slice of `None` entries. The active window
holds the account with the ceiling already deducted. After the dispatcher
matches the original Leave and Meter, settlement updates that entry in the
same Turn as departure. Only closed accounts can be read back. Detach
returns each final balance in its original position and leaves unopened
windows empty. The last open window and exhaustion fill the same positions,
so the Fund separately retains the current index.

The trusted profile supplies
validity, frequency and read-error bounds for
the original clock, the worst entry delay, and separate elapsed and
charged stop tails. Measure these obligations from the verified platform
profile. The board's nominal frequency and an emulator run cannot supply
physical worst-case bounds.

The dispatcher programs and confirms an early absolute comparison before
committing the Charge and Meter. The comparison must cover both the
charge ceiling and the window's closing edge. A fresh sample under the
joint Unit and Room Turn must still leave the certified entry margin.
An unsuccessful preparation leaves the Unit Ready and no budget
reserved. The timer owner settles any original programming effect.

The verified Timer capture saves the complete integer frame at the
admitted native span and returns through the original dispatcher stack.
The Unit remains Live. The dispatcher closes the Meter using the
original Clock. Room's ordinary Vacate cannot consume a funded
departure. Joint funded settlement checks the exact original Charge,
Meter receipt, departure kind and destination before committing the
placement and the Period balance under the same Room protection.
The Period account calculates the conservative charge from checked
duration bounds, without interpreting an interrupt or machine frame.
Only the joint commit may publish Ready. A subsequent occupation with its
own confirmed comparison and Charge restores the original frame through
the native return instruction. A normal entry return also settles the
actual elapsed interval before releasing its admission.

The approved span must preserve local machine controls and allow
suspension at any reachable interrupt point. Start and terminal paths
remain masked and fit the admitted bounds. Funded Units in this profile
use native budget suspension or return. The original comparator can also
cover the original Sign. A funded deadline wait uses the original Sign and clock. In a shared
dispatcher scope the Unit records the deadline in its local Meter and leaves
without acquiring a Turn. On the dispatcher stack `vacate_funded_with_sign`
checks the original Charge, closed Meter and Leave and commits the Sign
registration and Room placement together. A full Sign returns that Unit to
Ready with its own prepaid capacity reply, even if its target count passes
before it next runs. The single-dispatcher path can still register its
deadline on the qualified masked tail.

`begin_fund_detach` closes new Unit admissions for this exact participation.
Already admitted Units can use only the remaining original windows and quota.
If a Unit is Ready after the last quota expires, `stop_funded_ready_with_permit`
can retire the immediate Ready successor on the original dispatcher. It checks
the closing Fund, original occupancy, STOP holding and the kind of stack left
by settlement. An interrupted stack and a cooperative deadline reply each
require an explicit release proof. The original Sign must settle an armed
wait first. Cancellation consumes no additional budget.
After all Unit admissions, Charges, Meter and native return receipts,
Sign registrations and comparator effects have settled, `detach_fund`
closes the remaining account and returns the comparator, period records
and unused future window supply. The exact spent, free and excess amounts
remain readable in each issued period. A stale
Fund identity cannot admit a Unit to a later attachment on the same processor.
Period advance closes the old account using its exact key and retains its
settlement. Each funded participation has its own schedule and comparator.
The RV64 and AArch64 guests exercise actual interrupt and settlement
sequencing. Hardware worst-case time bounds require separate platform
qualification.

## Same-level IRQ entry

The trusted image builds an `entry::hook::Binding` with the resident receiver
owner and typed handling functions. `Binding::entry` requires a static
binding and supplies the Processor Treaty entry associated with that owner.
The RISC-V binding declares supervisor software and timer support
independently. The x86_64 runtime installation selects its actual vector.
The AArch64 runtime delivers a same-level IRQ and the admitted controller
distinguishes the source through its actual claim.

Execution preserves the native frame and borrows only the current capture
for the receiver. The receiver settles the actual source or retains its
obligation under the original owner. It runs with ordinary IRQs masked and
cannot acquire Turn. The end of the Hook callback returns control to Metal,
which owns the native same-level return. Cooperative Unit handoff still
uses the regular Execution and Room path.

### Native extended state

RV64 resident segments reserve an exclusive save image per group.
F and D share one floating image at the actual register width. Full V
requires F and D and has a separate image sized by the local VLENB. A
Clean group retains its exact image. A Dirty group writes back its full
state. Both operations close access before ordinary Rust resumes. An IRQ
with live extended state must match the resident segment's half-open PC
range before preservation and handler entry. Recoverable return keeps the
original image and resumes on the same Executor.

A trusted RV64 image can declare one immutable first-use instruction per
group. It reserves full writable capacity before publication and leaves
the group disabled on entry. The installed supervisor trap accepts only
the original illegal-instruction trap at the declared PC of the
never-opened group in the current Window. Native code establishes the
complete initial values and retries the same instruction. Other
exceptions take the terminal path. An unopened group preserves Absent
without touching its private image. A group still matching the installed
initial values preserves Initial and rebuilds them on return. Dirty state
uses the original reserved material; this optimization reduces private
image accesses while retaining the capacity required for a future write.

AArch64 uses base FP/SIMD for the ordinary ABI. Its asynchronous profiles
admit non-streaming SVE with actual VL=128 and SME unavailable, or SME and
SME2 through SME2.1 with both vector lengths at 128 and FA64 active. The
existing Q image covers the full overlapping Z registers at this VL.
The 1,168-byte IRQ Frame also owns predicates, FFR, and the original
streaming and matrix state. Actual ZA enable gates the sixteen matrix
slices, and admitted SME2 additionally preserves ZT0. The handler starts
outside streaming mode with ZA disabled and cleared predicates. On native
return, SVCR is restored before the overlapping registers.

x86_64 uses FXSAVE for its ordinary ABI. Asynchronous capture additionally
admits the standard 832-byte XSAVE image for exactly x87, SSE and AVX when
CPUID confirms the YMM high-lane location and current image size.
Both profiles require CET disabled and an empty IA32_XSS set when the
processor supports XSAVES. The 64-byte-aligned IRQ Frame accommodates this
exact standard image. The handler enters with initialized xstate and the
original hardware IRQ return restores the saved image.

Ordinary builds reject RV64 vector, AArch64 SVE/SME, and x86_64 AVX code
generation. Qualified assembly owns the additional instructions.

The fixed-local Fund can admit a resident segment using its exact native IRQ
range. Its certified stop bounds include the masked Unit entry and exit, any
native first-use initialization, and full save and restore. Each timer stop
preserves the original Window and publishes Leave on the dispatcher stack.
Vacate settles that Leave with the original Meter receipt. A later charged
occupancy restores the Window and native PC.

A separate ordinary entry admits terminal timer return from an exact native
span certified safe to abandon. The capture closes all register access before
the handler. The terminal return restores only the dispatcher, and Vacate
ends the Unit. The Unit's exclusive supply is released after its original
continuation retires. Its next owner starts from defined initial values.

An RV64 handler may run an eager, masked native scratch segment against
its own image after the interrupted Window is fully saved. The scratch
segment settles and closes its own access before the handler returns.

Two Harts with the same observed FLEN can share an ordinary floating
segment across a cooperative Pause. It closes the original resident
Window before leaving and restores from the Unit's exclusive image on
the admitted destination. This profile uses a masked native body and
preserves the new Hart's local registers. Asynchronous and vector
migration, larger Arm VL, and XSAVE components beyond AVX require their
own native admission.

## Cancellation

A trusted platform can stop a dormant Unit before its first submission.
Room admission and the cancellation decision share one protected scope.
`finish_end` retires the unused continuation, and `reap` returns the
cancellation outcome and releases the slot.

The native lifecycle guest exercises direct supervision, participation rounds,
Tick delivery and withdrawal on each supported architecture. The
`sign-deadline` guest follows a fixed-local Unit through a declined tick,
a later preemption and a wait on an empty Copy FIFO. A peer sends one byte
and ends. The first Unit receives the byte after the sender's PUSH grant
has been revoked, then returns its own end value. The dispatcher reaps both
Units and recovers the queue slots. [Verification guide](../server/tests/README.md)

See [Room](https://github.com/shuyra-arche/document-limen/blob/69129bd17f899b7ab7b70eae6cacfad612d86754/server/basis/room/README.md)
and [cooperative switching](https://github.com/shuyra-arche/document-limen/blob/d1d729b65f438e95dba525f0dfc59e8a816dcefc/server/metal/execution/cooperative.md)
for the participation and broader execution contracts.
