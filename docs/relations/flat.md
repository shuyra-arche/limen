# Flat declarations

[Method and scope](README.md) · [Test index](witnesses.md) · [Nest](nest.md)

## Follow a transfer

Start with [Flat::transfer](../../server/src/basis/hold/mod.rs#L294).
The request fixes the source, destination and grants. Under joint protection,
the operation rechecks the original Cell and prepares the destination before
removing the source. A repeated request can return the saved result even
after the Cell has moved again.

For the local decision, read [the Slot checks](../../server/src/basis/hold/slot.rs#L323)
in order. Lookup checks the Flat, generation and first page. Preparation
checks issuance, overlap and available storage. Publication consumes the
checked insertion. Removal hands back the original disposition.
The [round trip](../../server/tests/basis/hold/instance_reuse.rs#L241)
puts the same Cell back at the same page and retries the old plan.

Read [private Hold](../../server/src/basis/hold/mod.rs#L212) and
[shared Hold](../../server/src/basis/hold/mod.rs#L256) from the same starting
point. Both [check the destination](../../server/src/basis/hold/mod.rs#L197)
before taking a disposition. The private caller keeps its input on refusal.
The shared object keeps its original Root and return position across success.
Only the checked [insertion](../../server/src/basis/hold/slot.rs#L122) can
publish the new key. Retrying an accepted private Hold needs no second Cell.

Transfer keeps admission open. [Release](../../server/src/basis/hold/mod.rs#L395)
and ordinary DELETE [withdraw the open Cell](../../server/src/basis/hold/slot.rs#L307)
into its checked return position. Retrying Release can still recover the
result after the physical refund. [Acknowledgement and reuse](../../server/tests/basis/hold/instance_reuse.rs#L73)
separate that old result from a later request.

## Declaration comparison

The 157 rows cover both revisions. Follow **Before** to the original declaration
and **After** to its replacement. A dash means that name has no declaration
in that revision at the matched position. H links to host tests and G to
RV64 guest checks. A test may exercise several parts of a single transaction.

The row names and section headings preserve the original comparison.
Relative links follow the current code. See [owner paths](migration.md#coordinate-and-owner-paths)
for moved types and methods.

## `identity`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FlatId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/identity.rs#L5) | [type](../../server/src/basis/hold/identity.rs#L52) | **Merged.** The issuing position plus generation rejects an old Flat at a reused address. The common key already carries both. | [H03] |
| `Id` | — | [struct](../../server/src/basis/hold/identity.rs#L8) | **Shared.** One private issuer serves Flat and both request families. Typed positions prevent cross-owner use. Equal numbers on different positions establish no order. | [H02] [H07] |

## Module root

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Error` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L69) | [enum](../../server/src/basis/hold/mod.rs#L64) | **Contract.** A busy Turn permits retry. A stale key, exhausted supply or rejected source requires different action. Propagate each owner's failure. | [H05] [H13] |
| `Phase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L121) | [enum](../../server/src/basis/hold/mod.rs#L116) | **Observation.** Read vacancy, live admission, retirement and completion from the instance and its issuance state. No phase field needs updating. | [H01] [H02] |
| `Lifecycle` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L130) | — | **Removed.** Closing issuance prevents new entries. Rechecking the lowest surviving range after each return handles an intervening removal without a saved page cursor. | [H04] [H01] |
| `Admission` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L149) | — | **Removed.** Check publication at new admission. Accepted work settles by its original grant. The caller no longer chooses whether to bypass closure. | [H05] [H30] |
| `Instance` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L154) | [struct](../../server/src/basis/hold/slot.rs#L29) | **State.** An empty index can be new, exhausted or retiring. Only the instance knows its issuance budget, retirement receiver and optional content source. | [H22] [H18] |
| `FlatStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L171) | [type](../../server/src/basis/hold/mod.rs#L126) | **Merged.** A protected position survives reclamation to guard reuse. It already supplies the address used by the key. | [H03] [H02] |
| `Flat` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L178) | [struct](../../server/src/basis/hold/mod.rs#L130) | **Identity.** The key identifies one incarnation. Its immutable page count and granule bound coordinates even for an empty tree. Resolve storage through the key. | [H01] [H33] |

## `construction`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FlatObject` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/construction.rs#L15) | [struct](../../server/src/basis/hold/construction.rs#L15) | **Shared.** The same owner can carry DELETE or leave it with the supervisor. The permit parameter prevents a recovery object from bypassing grouped publication. | [H01] [H22] |
| `FlatObjectSlot` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/construction.rs#L69) | [struct](../../server/src/basis/hold/construction.rs#L75) | **Capacity.** Shared return needs an object slot and a DELETE receiver. Pairing them privately prevents exchanging receivers between two same-typed objects. | [H01] [H30] |

## `authority`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `IssueSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/authority.rs#L4) | [struct](../../server/src/basis/hold/authority.rs#L4) | **Checked input.** Only the checked issuer can supply this zero-sized argument to the common root constructor. A Flat reference alone cannot publish authority. | [H10] |
| `DeriveSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/authority.rs#L18) | [struct](../../server/src/basis/hold/authority.rs#L18) | **Checked input.** A child requires a checked parent and narrowing. Authority to issue an original root cannot stand in for that parent. | [H10] |
| `FlatRight` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/authority.rs#L21) | [enum](../../server/src/basis/hold/authority.rs#L21) | **Contract.** Selection and splitting the same window enable different operations. A single choice rules out undefined combinations. | [H05] [H16] |
| `FlatPermit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/authority.rs#L34) | [struct](../../server/src/basis/hold/authority.rs#L34) | **Checked input.** Bind instance, range and operation together. Authority over bytes does not allow moving a holding, even at identical coordinates. | [H05] [H33] |
| `FlatIssuer` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/authority.rs#L42) | [type](../../server/src/basis/hold/authority.rs#L42) | **Merged.** Reuse Cage issuance, keyed by Flat. Republishing a returned object can change the root without changing its geometry. The publisher retains management. | [H10] [H03] [H73] [H74] [H75] |

## `slot`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SlotId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/mod.rs#L33) | — | **Removed.** The original space and local generation identify one publication. Drop the extra serial from lookups while enforcing the aggregate issuance limit on the instance. | [H03] [H18] |
| `HeldAt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/mod.rs#L36) | [struct](../../server/src/basis/hold/flat.rs#L54) | **Identity.** An exact range search needs its start. The same start can be reused, so the key must also match the Flat and generation. | [H03] [H05] |
| `SlotObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/mod.rs#L43) | [struct](../../server/src/basis/hold/slot.rs#L43) | **Observation.** Equal logical ranges may hold different Cells or physical ranges. Expose both in observations and supply the common scope and start only once in conversion history. | [H05] [H16] |
| `Disposition` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/mod.rs#L59) | — | **Removed.** Derive recovery from the instance, maintenance from the binding and residence from publication. Check that candidates remain under maintenance at creation, reopen and removal. | [H25] [H29] |
| `SlotRecord` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/mod.rs#L65) | [struct](../../server/src/basis/hold/slot.rs#L66) | **Material.** Each live entry owns the Cell disposition, range and optional maintenance and content links. Rebalancing cannot copy that material. Keep keys out of the payload. | [H06] [H03] |

## `slot/index`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SlotStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/index.rs#L24) | [type](../../server/src/basis/hold/slot.rs#L110) | **Merged.** Use the supplied RegionStorage entries and tree links directly. One table defines the capacity. | [H03] |
| `SlotInsertion` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/index.rs#L40) | [struct](../../server/src/basis/hold/slot.rs#L113) | **Temporary.** Only the Slot owner can assemble the insertion path, checked key and Turn witness. Private and shared Hold use that key to select the prepared destination. Check total capacity before replacement and find the path again after deleting the inputs. | [H05] [H18] |
| `SlotIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/index.rs#L52) | — | **Removed.** Lane handles containment and occupancy. A full table can merge in place. Splits need only net growth. The instance still limits cumulative issuance. | [H18] [H17] |

## `slot/reference`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SlotLocator` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/reference.rs#L9) | — | **Removed.** The key in HeldAt leads to permanent Flat storage. Recheck generation and actual start on discovery and final write. | [H03] |
| `SlotPlan` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/reference.rs#L45) | [struct](../../server/src/basis/hold/slot.rs#L278) | **Temporary.** Include the physical Cell when discovering the lock set. A holding can move before acquisition. Recheck its relationship and remove only the planned Cell. Transfer keeps it open, while Release and ordinary DELETE shut admission. | [H06] [H04] |

## `slot/request`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SlotOperation` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L24) | [type](../../server/src/basis/hold/request.rs#L53) | **Merged.** Instantiate the operation with target coordinates and no output yet. The original publication distinguishes shared and private holds. No speculative result key is needed. | [H05] |
| `SlotResult` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L141) | [enum](../../server/src/basis/hold/request.rs#L127) | **Observation.** Hold and transfer return a new position. Release reports the old position and surrendered Cell. The allocation may still await refund. | [H05] [H06] |
| `Slot` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L163) | — | **Removed.** Request already owns generation, observers and the terminal state. Keeping a second input and result pair would duplicate the same operation. | [H07] [H08] |
| `SlotRequest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L166) | [type](../../server/src/basis/hold/request.rs#L200) | **Merged.** Specialize Request with SlotOperation and Completed. One request owns the result and wait count. | [H08] [H05] |
| `SlotRequestId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L203) | [type](../../server/src/basis/hold/request.rs#L201) | **Merged.** Use the typed request position and generation. A waiter on an older request cannot confirm its successor. | [H07] [H03] |
| `SlotReceipt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/slot/request.rs#L227) | [struct](../../server/src/basis/hold/request.rs#L223) | **Observation.** Two requests can yield the same result. Return the request key with it and keep reuse blocked until observers depart. | [H08] [H05] |
| `Operation` | — | [struct](../../server/src/basis/hold/request.rs#L28) | **Shared.** Store the common installed authority once with the change. A completed change can reproduce the original input and result without copying an actionable holding. | [H05] |
| `Change` | — | [enum](../../server/src/basis/hold/request.rs#L34) | **Contract.** Hold needs material, transfer needs the origin and a second grant, release needs an exact receiver. Separate alternatives prevent invalid field combinations. | [H06] [H05] |
| `Completed` | — | [type](../../server/src/basis/hold/request.rs#L54) | **Alias.** Complete the operation with the published HeldAt or surrendered CellId. Recover the target offset from that position and recheck original authority on retry. | [H05] [H03] |

## `result`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Receipt` | — | [type](../../server/src/basis/hold/result.rs#L29) | **Alias.** Both synchronous commits have neither pending work nor outstanding registrations. Share single-write storage. Conversion checks grants, order and outputs. Confirmation checks batch, boundary and evidence. Keep their distinct mismatch errors. | [H27] [H16] [H21] |
| `Prepaid` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/result.rs#L8) | [type](../../server/src/basis/hold/result.rs#L136) | **Merged.** Use the common generation and observer count. Cancellation still waits for observers. Exhausting generations and overflowing readers fail independently. | [H08] [H09] |
| `Request` | — | [type](../../server/src/basis/hold/result.rs#L75) | **Alias.** Protect the common position and specialize by work and result. Each original operation still decides admission and exit. | [H07] [H11] |
| `RequestId` | — | [type](../../server/src/basis/hold/result.rs#L98) | **Alias.** The typed storage and generation identify the request. A key cannot confirm another work type or retain a borrow. | [H07] [H03] |

## `care`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `CareBinding` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L37) | [struct](../../server/src/basis/hold/maintenance/mod.rs#L24) | **State.** A held range may allow ordinary access, be under maintenance alone or have an active receiver. Link only the request and optional receiver. The Cell decides the physical round and control. | [H11] [H12] |
| `Settlement` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L69) | — | **Removed.** Both exits require the same DELETE and stable boundary. Content still rejects withdrawing a published page as a candidate. Preservation and discard remain distinct. | [H25] [H30] |
| `BoundRequest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L75) | — | **Removed.** Borrow active information through the original slot and request generation. Takeover updates original consent. Exit emits one receipt without copying control, binding or round. | [H11] [H10] |
| `PreparedExit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L106) | [struct](../../server/src/basis/hold/maintenance/mod.rs#L58) | **Temporary.** Check every input before closing the first Cell. Carry each request and checked receipt for this Turn. Dropping an unaccepted plan leaves the material untouched. | [H17] [H31] |
| `CareSlice` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L132) | [struct](../../server/src/basis/care/mod.rs#L27) | **Contract.** Different physical ranges, last access, control and byte rights change admission on the same holding. Consume those bounds at preparation. | [H12] [H14] |
| `Succession` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/mod.rs#L174) | — | **Removed.** The absence of a physical round selects consent. An exact existing round selects takeover. During closure only the already promised takeover remains legal. | [H10] [H11] |

## `care/control`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Authority` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/control.rs#L18) | [enum](../../server/src/basis/hold/maintenance/control.rs#L17) | **Shared.** Share the choice of ordinary and batch-issued recovery sources. A read reference suffices for discovery. Actual control rechecks the founding batch and installation, whose generation can advance separately. | [H10] [H30] |
| `ControlObservation` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/control.rs#L23) | — | **Removed.** The Cell owns current control. Record the proposing installation and a read reference for locating the successor. A second complete observation would age independently. | [H10] [H03] |
| `CareControl` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/control.rs#L44) | [struct](../../server/src/basis/hold/maintenance/control.rs#L28) | **Checked input.** Private construction separates an operator from an observer. Ordinary holdings and recovery groups require different issuance checks before admission. | [H10] [H29] |
| `Successor` | — | [type](../../server/src/basis/hold/maintenance/control.rs#L23) | **Alias.** Specialize the source choice with read references. After the proposer exits, an installation number alone cannot locate the promised receiver for locking. | [H10] [H30] |

## `care/request`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `CareRequest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L18) | [type](../../server/src/basis/hold/maintenance/request.rs#L24) | **Merged.** Store actual maintenance work and its receipt in Request. Reuse the generation, retention and closure rules. | [H11] [H08] |
| `Request` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L20) | — | **Removed.** The two common request parameters determine the entire prepaid state. Remove the local forwarding type and lock wrapper. | [H07] |
| `Offer` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L23) | [struct](../../server/src/basis/hold/maintenance/request.rs#L28) | **Contract.** The target can move before opening. Match HeldAt, mode, initiating installation and promised successor. Recheck the Cell reached through that holding. | [H10] [H03] |
| `Duty` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L33) | — | **Removed.** Consent can be absent, still original or taken over. The existing result represents those cases. Control stays with Cell and DELETE with retirement. | [H11] [H30] |
| `Active` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L58) | [struct](../../server/src/basis/hold/maintenance/request.rs#L38) | **State.** Identical rounds can have unused or consumed consent. Keep only the round and takeover result, borrowed through private fields to prevent copying the entire authority. | [H10] [H11] |
| `Work` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L82) | [enum](../../server/src/basis/hold/maintenance/request.rs#L64) | **Contract.** An unaccepted offer, consent before opening and an open round permit different actions. Share the offer across the first two and drop it on opening. | [H10] [H11] |
| `CareRequestId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L89) | [type](../../server/src/basis/hold/maintenance/request.rs#L25) | **Merged.** Use the request family, permanent position and generation. An equally numbered round elsewhere cannot confirm this request. | [H08] [H11] |
| `CareRequestState` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L113) | [enum](../../server/src/basis/hold/maintenance/request.rs#L71) | **Observation.** Waiters need to distinguish consent, opening and receipt collection. Expose the phase, round or receipt without disclosing takeover authority. | [H11] [H30] |
| `CareResult` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L121) | [enum](../../server/src/basis/hold/maintenance/request.rs#L79) | **Contract.** Reopening, returning and converting leave different obligations on the holding and source. A success bit loses the next action. | [H11] [H16] |
| `CareReceipt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/request/mod.rs#L128) | [struct](../../server/src/basis/hold/maintenance/request.rs#L86) | **Observation.** The request may outlive its slot or Cell. Preserve position, round, last access, result and takeover evidence without consulting a replacement. | [H11] [H16] |

## `care/zero`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `CareZero` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/zero.rs#L14) | [type](../../server/src/basis/care/zero.rs#L15) | **Merged.** Zero specializes the shared operation with one write side. The same receiver and accounting suffice. | [H11] [G01] |

## `care/copy`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `CareCopy` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/copy.rs#L23) | [type](../../server/src/basis/care/copy.rs#L24) | **Merged.** Copy takes a read side and a write side in that order. Check width, exclusion and return against both original materials. | [H12] [G01] |

## `care/receiver`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Side` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L64) | [struct](../../server/src/basis/care/receiver/mod.rs#L33) | **Shared.** Pair each logical position with one physical side. Preparation uses access inputs. History needs only the round and local key, with no repeated Flat address. | [H12] [H03] |
| `CareOutcome` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L80) | [enum](../../server/src/basis/care/receiver/mod.rs#L49) | **Contract.** Cancellation and a completed write can both return all material. Retry must know whether the byte effect occurred. | [H12] [G01] |
| `CareReceiver` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L87) | [enum](../../server/src/basis/care/receiver/mod.rs#L56) | **Identity.** One slot must find the original one- or two-sided receiver. A single `grip::Id` cannot locate its peer or determine operation and direction. | [H12] [H14] |
| `Work` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L175) | — | **Removed.** Keep the original requests. Admission adds all mappings and registrations together. | [H12] |
| `History` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L181) | [type](../../server/src/basis/care/receiver/mod.rs#L168) | **Merged.** A side carrying the original round and local access key reconstructs the exact `grip::Id`. The round supplies the Cell and rejects a foreign use. | [H11] [H03] |
| `Receipt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L188) | — | **Removed.** The terminal value pairs ordered history with the outcome. It holds no grant, mapping or registration. | [H12] [G01] |
| `SettlementSide` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L197) | — | **Removed.** Collect settlement locks from ordered history. The original keys already locate permanent Flat storage and each exact Cell. | [H12] [H13] |
| `Settlement` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L213) | [struct](../../server/src/basis/care/receiver/mod.rs#L182) | **Observation.** Copy ordered identities and registration locators for lock discovery. Recheck both under the final Turn. | [H12] [H13] |
| `Position` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L230) | [type](../../server/src/basis/care/receiver/mod.rs#L178) | **Alias.** Pending owns the original slots and accesses. Ready retains only the result until acknowledgement. | [H11] [G01] |
| `Access` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L232) | [struct](../../server/src/basis/material/general/care/usage.rs#L92) | **Moved.** Physical access owns the ordered requests and one optional array of mapping and registration pairs. A one-sided Copy admission cannot be represented. | [H12] [H13] |
| `Operation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/mod.rs#L316) | [Receiver](../../server/src/basis/care/receiver/mod.rs#L233) | **Shared.** The receiver protects one result position. A separate atomic claim distinguishes unclaimed, executing and completed bytes outside the Turn. | [G01] [H12] |
| `Group` | — | — | **Removed.** The ordered arrays have the same length in each branch. A settled result has no use for live slots or grants. | [H12] [H15] |

## `care/receiver/effect`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `EffectClaim` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/care/receiver/effect.rs#L22) | [struct](../../server/src/basis/care/receiver/effect.rs#L21) | **Material.** Only the winning executor can use the byte ranges outside the lock. Retain them and the completion location through the effect. Dropping the claim cannot report success. | [G01] [H14] |

## `conversion`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `ConversionSource` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L38) | [type](../../server/src/basis/hold/conversion.rs#L42) | **Merged.** Use the common input shape with holding, round, last access, request and live operating authority. A receipt key cannot start conversion. | [H16] [H20] |
| `Boundary` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L62) | — | **Removed.** Project live arguments into the maintenance boundary. For replay retain only local keys, the request and original installation instead of a second full boundary. | [H20] [H21] |
| `Operation` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L83) | — | **Removed.** Later output starts recover split cuts. CellId locates destination storage. The receipt determines direction and order, eliminating three parallel lists of facts. | [H17] [H16] |
| `ConversionReceipt` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L126) | [enum](../../server/src/basis/hold/conversion.rs#L88) | **Shared.** One-to-many and many-to-one exclude each other. Use one ordered shape for public positions and exact history. Equal geometry still requires matching requests and installations. | [H16] [H17] |
| `Completed` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L138) | — | **Removed.** One terminal record contains common scope, grants and ordered history. Project the public result from it without another input and receipt pair. | [H16] [H20] |
| `FlatConversion` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/conversion.rs#L145) | [type](../../server/src/basis/hold/conversion.rs#L158) | **Merged.** Replay and confirmation can outlive the holdings. With synchronous commit and no pending readers, a protected optional result suffices. | [H16] [H21] [H19] |
| `Input` | — | [struct](../../server/src/basis/hold/conversion.rs#L34) | **Shared.** Use the same fields with live grants on entry and identities in history. Check full scope before shortening keys or a foreign local number could match. | [H20] [H16] |
| `RecordedInput` | — | [type](../../server/src/basis/hold/conversion.rs#L43) | **Alias.** The Flat supplies the slot namespace and the round supplies the last access scope. Compare complete incoming scopes, generations, request and control. | [H20] |
| `History` | — | [type](../../server/src/basis/hold/conversion.rs#L99) | **Alias.** Store checked inputs and local output keys with their ranges. Each range supplies its start. The original receipt survives destination reuse. | [H17] [H03] |
| `Position` | — | [type](../../server/src/basis/hold/conversion.rs#L100) | **Alias.** Share one Flat and installed grant per result. Failed confirmation preserves that record. An empty position after success cannot certify a prior conversion. | [H16] [H21] |

## `data`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Publication` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/mod.rs#L44) | [struct](../../server/src/basis/hold/data/mod.rs#L63) | **Identity.** Restoring the same version twice produces different decisions. An observation must identify both the version and its original decision generation. | [H24] [H29] |
| `Residence` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/mod.rs#L50) | — | **Removed.** An absent publication identifies a gated candidate. A present one identifies resident bytes. The optional publication already distinguishes both states. | [H25] [H29] |
| `ContentExit` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/mod.rs#L56) | — | **Removed.** Restore and resume reopen. Preserve and discard release. Derive exit from the real maintenance result so a second parameter cannot contradict it. | [H30] [H29] |
| `ContentError` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/mod.rs#L62) | [enum](../../server/src/basis/hold/data/mod.rs#L52) | **Contract.** Confirmation can free capacity for retry. Stale decisions, revoked authority and incompatible operations demand other responses. Preserve underlying Pend errors. | [H24] [H31] |
| `Data` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/mod.rs#L74) | [struct](../../server/src/basis/hold/data/mod.rs#L229) | **State.** Published bytes and a pending decision vary independently. Keep the local publication and at most one pending key. Withdrawing a candidate must settle that decision without a history scan. | [H24] [H25] |
| `LocalPublication` | — | [type](../../server/src/basis/hold/data/mod.rs#L71) | **Alias.** Recover the namespace from the enclosing Flat or retained source. A local generation and version preserve the old publication even after history confirmation. | [H24] [H29] |

## `data/confirmation`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `IssueSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/confirmation.rs#L5) | [struct](../../server/src/basis/hold/data/confirmation.rs#L5) | **Checked input.** Check the source grant and new decision together before issuing evidence. A generic issuer must not issue it independently. | [H27] [H29] |
| `ContentConfirmationReceipt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/confirmation.rs#L19) | [struct](../../server/src/basis/hold/data/confirmation.rs#L89) | **Observation.** Return the original batch, contract, decision and evidence destination. Replaying after receiver reuse must name the first delivery. | [H27] [H24] |
| `ContentConfirmation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/confirmation.rs#L27) | [type](../../server/src/basis/hold/data/confirmation.rs#L112) | **Merged.** Confirming a decision or reclaiming evidence first must preserve replay. One protected optional delivery record covers both orders. | [H27] [H26] |
| `Saved` | — | [type](../../server/src/basis/hold/data/confirmation.rs#L98) | **Alias.** Pair the same checked decision binding with the receiver identity. The binding reconstructs the contract without storing another public receipt. | [H27] [H24] |

## `data/construction`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FoundingSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/construction.rs#L20) | [struct](../../server/src/basis/hold/data/construction.rs#L21) | **Checked input.** Publish only after checking the directory, whole receiver batch, independent DELETE position and root supply. An individual grant cannot prove this founding transaction. | [H22] [H23] |
| `RecoverableObject` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/construction.rs#L23) | [type](../../server/src/basis/hold/data/construction.rs#L25) | **Merged.** Parameterize the ordinary Flat object with recovery permissions and actual DELETE. Its permit type still excludes ordinary publication. | [H22] [H23] |
| `RecoverableConstruction` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/construction.rs#L38) | [struct](../../server/src/basis/hold/data/construction.rs#L31) | **Material.** The same empty Flat can have different private reservations, destinations, discard limits and content tables. Recover them together before success. After publication retrieve only the original batch. | [H22] [H23] |
| `ConstructionState` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/construction.rs#L46) | — | **Removed.** The common exclusive choice holds either private tables and an optional offer or the published identity. It excludes duplicate tables and an ownerless intermediate state. | [H22] [H23] |
| `Construction` | — | [type](../../server/src/basis/hold/data/construction.rs#L41) | **Alias.** Use the common handoff between mutable tables and replay of an issued batch. A pending offer binds the original issuer. Rejection preserves private material. | [H22] [H23] |

## `data/contract`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RecoveryRole` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L18) | [enum](../../server/src/basis/hold/data/contract.rs#L18) | **Contract.** Reading history, selecting, maintaining, taking over and deleting have different effects. History access cannot discard. Only explicit inclusion widens an action. | [H26] [H31] |
| `RecoveryPermit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L49) | [struct](../../server/src/basis/hold/data/contract.rs#L40) | **Checked input.** A founding permit identifies one proposed Flat, its exclusive page end and role. The later window can be narrower. See [consent before publication](memory.md#why-recovery-keeps-separate-records). | [H76] [H22] [H26] [H25] |
| `RecoveryIssue` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L97) | [type](../../server/src/basis/hold/data/contract.rs#L88) | **Alias.** Apply grouped delivery with fixed role count. Missing the last root must leave the first recipient empty too. | [H22] [H23] |
| `RecoveryIssuer` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L98) | [type](../../server/src/basis/hold/data/contract.rs#L89) | **Alias.** Use the common issuer generation. Equal destinations cannot substitute a different owner for a pending offer. | [H22] [H23] |
| `RecoveryOffer` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L99) | [type](../../server/src/basis/hold/data/contract.rs#L90) | **Alias.** Retain the ordered batch and receiver conditions in the ordinary offer. No second issuance phase is needed. | [H22] [H23] |
| `RecoveryReceiver` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L100) | [type](../../server/src/basis/hold/data/contract.rs#L91) | **Alias.** Give each destination its ordinary receiver position. Reuse at the same address cannot replay original consent. | [H22] [H26] |
| `RecoveryConsent` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L101) | [type](../../server/src/basis/hold/data/contract.rs#L92) | **Alias.** Match the exact item of the original batch. Two roles at a shared destination cannot spend one consent twice. | [H22] [H23] |
| `RecoveryHolding` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L102) | [type](../../server/src/basis/hold/data/contract.rs#L93) | **Alias.** Follow the current holding to recheck root and role. An observation key cannot initiate maintenance or release. | [H30] [H31] |
| `RecoveryReference` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L103) | [type](../../server/src/basis/hold/data/contract.rs#L94) | **Alias.** Use a read reference to the same receiver. An observer cannot reconstruct operating authority from it. | [H26] [H27] |
| `Source` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/contract.rs#L109) | [struct](../../server/src/basis/hold/data/contract.rs#L100) | **State.** Roles can be revoked separately, history confirmed independently and the source temporarily unbound. Keep roots, issue, history and the unique reverse Span link once at the Flat. | [H22] [H42] |

## `data/decision`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Version` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L14) | [type](../../server/src/basis/hold/data/mod.rs#L87) | **Alias.** Require a nonzero data version with the primitive type. Restoring identical data still needs a separate publication generation. | [H24] |
| `DecisionId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L17) | [type](../../server/src/basis/hold/data/mod.rs#L90) | **Merged.** Use the Flat key family with a typed history position. Keep decision and slot keys distinct when shortening. A stale confirmation cannot erase a reused entry or a matching number in another Flat. | [H24] [H27] |
| `Boundary` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L20) | [struct](../../server/src/basis/hold/data/mod.rs#L93) | **Contract.** A page can enter many rounds and a round can become stable again after exceptional access. Match the original holding, round and last access on controlled exit too. | [H24] [G01] |
| `Action` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L27) | [enum](../../server/src/basis/hold/data/mod.rs#L100) | **Contract.** Restore requires a candidate. Resume and preserve require residence. Discard adds closure and authority checks. The action determines version constraints and exit. | [H24] [H30] |
| `Spec` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L35) | [struct](../../server/src/basis/hold/data/mod.rs#L108) | **Contract.** A boundary alone confuses preserve with resume. Action or version alone can cross pages. Issue and independent receipt compare the same complete terms. | [H24] [H27] |
| `DecisionState` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L41) | [enum](../../server/src/basis/hold/data/mod.rs#L114) | **Observation.** Observers distinguish pending, cancelled and successful actions. Derive cancellation of an opening on closure from phase and reconstruct success from action and decision key. | [H24] [H30] |
| `Decision` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L51) | [struct](../../server/src/basis/hold/data/mod.rs#L124) | **Observation.** Return identity, terms and result together. Confirming by state alone could acknowledge an identical successor after cancellation. | [H24] [H27] |
| `State` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L60) | [enum](../../server/src/basis/hold/data/index.rs#L19) | **State.** Only an unsettled record binds an issue and its exact original publication. Retirement hides an opening from new consumers while its Slot link can still require cancellation. | [H24] [H31] |
| `Terms` | — | [struct](../../server/src/basis/hold/data/mod.rs#L190) | **Shared.** Share compact terms between decision and confirmation history. Check access against its round first. Keys recover Flat and Cell even after the objects depart. | [H24] [H27] |
| `Record` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L66) | [struct](../../server/src/basis/hold/data/index.rs#L28) | **State.** After unbinding, a caller must still distinguish cancellation from success for the original terms. The table owns identity. The current slot cannot fill in old results. | [H24] [H26] |
| `ContentPreparation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L139) | [struct](../../server/src/basis/hold/data/mod.rs#L263) | **Temporary.** Check the boundary, publication, previous pending entry and capacity before issuing evidence. Failure preserves the old entry. On success settle it before linking the new decision. | [H24] [H23] |
| `ContentCommit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L147) | [type](../../server/src/basis/hold/data/mod.rs#L278) | **Merged.** Specialize settlement with a verified exit consumed under the same Turn. Missing evidence or a wrong role cannot produce the value. | [H29] [H30] |
| `ContentCancellation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/decision.rs#L158) | [type](../../server/src/basis/hold/data/mod.rs#L279) | **Merged.** The empty settlement payload permits only cancellation. It cannot publish bytes without a verified exit. | [H24] [H25] |
| `Settlement` | — | [struct](../../server/src/basis/hold/data/mod.rs#L272) | **Shared.** Pass the decision and checked outcome to the writer under one guard. Separate commit from cancellation by payload and consume the proof in that step. | [H24] [H30] |
| `Admission` | — | [type](../../server/src/basis/hold/data/mod.rs#L281) | **Alias.** Return the checked commit or the original rejection. A failed admission leaves no reusable approval. | [H29] [H31] |

## `data/disposition/retirement`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SettledContent` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/disposition/retirement.rs#L20) | [struct](../../server/src/basis/hold/data/disposition/retirement.rs#L20) | **Checked input.** A missing pending key can mean no preparation or settled content. Only actual exit in this Turn authorizes handing the boundary to physical return. | [H25] [H30] |
| `Release` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/disposition/retirement.rs#L31) | [enum](../../server/src/basis/hold/data/disposition/retirement.rs#L31) | **Contract.** A live controller needs release authority. An accepted DELETE needs the retirement record and current first entry. They compete for one return. | [H30] [H32] |

## `data/evidence`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `ContentEvidenceRole` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L12) | [enum](../../server/src/basis/hold/data/confirmation.rs#L17) | **Observation.** Derive preserve, accept or discard evidence from the action. Compare the full action to distinguish restore from resume under the same role. | [H24] [H29] |
| `ContentEvidencePermit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L21) | — | **Removed.** Carry Spec through offer, consent, registration and receipt. Publishing still needs the original issuer. The receiver rechecks boundary and action even if the derived role agrees. | [H24] [H27] [H31] |
| `ContentEvidenceIssue` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L43) | [type](../../server/src/basis/hold/data/confirmation.rs#L23) | **Alias.** Use a one-item delivery group. Only consent at the intended receiver can publish the evidence with the pending decision. | [H29] [H31] |
| `ContentEvidenceIssuer` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L44) | [type](../../server/src/basis/hold/data/confirmation.rs#L24) | **Alias.** Reuse ordinary issuance identity and replay. The same decision cannot issue a second time. | [H24] [H27] |
| `ContentEvidenceOffer` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L45) | [type](../../server/src/basis/hold/data/confirmation.rs#L25) | **Alias.** Locate the batch and terms in the common offer. An offer can precede acceptance, so it cannot prove delivery. | [H29] [H31] |
| `ContentEvidenceReceiver` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L46) | [type](../../server/src/basis/hold/data/confirmation.rs#L26) | **Alias.** Use the prepaid destination. A later receiver at the same address cannot take the earlier generation's place. | [H29] [H31] |
| `ContentEvidenceConsent` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L47) | [type](../../server/src/basis/hold/data/confirmation.rs#L27) | **Alias.** Require current consent from the original destination. Ordinary withdrawal and acceptance decide which wins. | [H24] [H29] |
| `Evidence` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L48) | [type](../../server/src/basis/hold/data/confirmation.rs#L28) | **Alias.** Obtain the actual holding through the ordinary receiver. Resolve batch and rights again on use because an old receipt may outlive authority. | [H29] [H31] |
| `ContentEvidenceBinding` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L52) | [struct](../../server/src/basis/hold/data/confirmation.rs#L33) | **Shared.** Identical terms can be offered repeatedly. Compare decision key, compact terms and original batch for both confirmation and execution. Version alone is ambiguous. | [H24] [H27] |
| `ResolvedContentEvidence` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/evidence.rs#L58) | — | **Removed.** Pass the resolved value straight to a same-Turn check. Recheck slot, boundary, pending decision and phase before authorizing commit. No resolved object escapes. | [H29] [H31] |

## `data/index`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `ContentStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/index/mod.rs#L11) | [type](../../server/src/basis/hold/data/index.rs#L12) | **Merged.** Supply the ordinary generational table. Failure to reserve a fresh entry must preserve the current decision. | [H24] [H23] |
| `ContentIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/index/mod.rs#L29) | [type](../../server/src/basis/hold/data/index.rs#L15) | **Merged.** The table owns Flat scope, positions and count. Add decision checks at use. Old confirmed generations become unreachable. | [H24] [H26] |

## `data/index/history`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `ContentHistoryCursor` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/index/history.rs#L9) | [type](../../server/src/basis/hold/data/index.rs#L176) | **Merged.** Scope the scan position to the issuing Flat. Reusing that position on a successor must fail. A cursor cannot confer history access. | [H24] [H26] [H68] |
| `ContentHistoryDiscovery` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/index/history.rs#L15) | [type](../../server/src/basis/hold/data/index.rs#L177) | **Merged.** Use bounded discovery with a match, more work or end. Preserve the cursor on rejection and reset only at end. An empty portion cannot end a scan early. | [H24] [H26] [H68] [H69] |

## `data/source`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RecoveryWindow` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/source.rs#L18) | [struct](../../server/src/basis/hold/data/source.rs#L22) | **Checked input.** Carry the original Flat, page coordinates and both actual holdings through binding. Selection does not imply recovery authority. Recheck each and derive storage from identity. | [H42] [H29] |
| `ResidentPage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/source.rs#L26) | [struct](../../server/src/basis/hold/data/source.rs#L30) | **Temporary.** A window can span several pages and one page can change publication. Borrow the window and check the entire holding and publication alongside live authority. | [H29] [H24] |
| `BoundSource` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/data/source.rs#L90) | — | **Removed.** Move the window into the Span. The reverse registration at Flat decides whether binding persists. A duplicate target, range and grants could survive unbinding. | [H42] [H25] |

## `retirement`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RetirementStep` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/mod.rs#L19) | — | **Removed.** DELETE stops additions and replacements while unrelated departures continue. Recheck the first surviving key on every step. A saved stride can become stale. | [H04] [H03] |
| `Candidate` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/mod.rs#L33) | [struct](../../server/src/basis/hold/retirement/mod.rs#L19) | **Temporary.** Carry the discovered holding to collect the Cell and return locks. Recheck the first entry and its receiver on reentry before transferring material. | [H04] [H28] |
| `RetirementProgress` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/mod.rs#L40) | [enum](../../server/src/basis/hold/retirement/mod.rs#L26) | **Observation.** Distinguish progress owned by the DELETE receiver from return owed elsewhere by Cell. Logical retirement cannot prove physical refund. | [H28] [H04] |
| `RetirementMaintenance` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/mod.rs#L51) | [struct](../../server/src/basis/hold/retirement/mod.rs#L37) | **Observation.** After the initiator leaves, DELETE must still discover the round, request and possible receiver of the first entry. Acceptance alone cannot prove effect completion. | [H30] [H11] |

## `retirement/record`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Record` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/record.rs#L11) | [type](../../server/src/basis/hold/retirement/record.rs#L16) | **Merged.** Represent absence, custody of the original Flat and a surviving receipt with Outcome. Read admission at the Flat. An older receipt can outlive instance reuse. | [H01] [H03] |
| `FlatRetirement` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/record.rs#L33) | [struct](../../server/src/basis/hold/retirement/record.rs#L31) | **Capacity.** DELETE can outlive publication. It owns the optional recovery receiver, independent result and one in-flight Cell return. Unconfirmed results block reuse. | [H28] [H22] |
| `RecoveryDeleteReceiver` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/record.rs#L135) | [struct](../../server/src/basis/hold/retirement/record.rs#L144) | **Checked input.** Expose only consent and withdrawal for this DELETE destination. Retirement keeps the actual receiver so consenting cannot transfer deletion power. | [H22] [H23] |
| `FlatDelete` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/record.rs#L165) | [struct](../../server/src/basis/hold/retirement/record.rs#L174) | **Checked input.** Starting or resuming DELETE requires its independent owner and generation. An address alone could delete a successor. | [H03] [H30] |
| `DeleteReceipt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/record.rs#L171) | [struct](../../server/src/basis/hold/retirement/record.rs#L180) | **Identity.** Acknowledge only the receipt produced for the completed generation. Preexisting DELETE authority proves neither logical completion nor an empty physical receiver. | [H01] [H02] |

## `retirement/returning`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FlatReturn` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/retirement/returning.rs#L12) | [struct](../../server/src/basis/hold/retirement/returning.rs#L12) | **Checked input.** Delegate only inspection and continuation of the original return. Recheck generation and actual Cell at every step. The delegate cannot start DELETE or insert other material. | [H03] [H28] |

## `snapshot`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Placement` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/snapshot.rs#L18) | [struct](../../server/src/basis/hold/snapshot.rs#L27) | **Material.** Three supplies can run short independently. Check and transfer them together before a snapshot exists to identify the result. | [H34] [H33] |
| `Snapshot` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/snapshot.rs#L25) | [struct](../../server/src/basis/hold/snapshot.rs#L36) | **Checked input.** After delivery the reader can check its bound and local position without locking Flat. The origin is zero and DELETE supplies Flat identity. Reading and deleting require separate rights. | [H34] [H33] |

## `storage`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `State` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/flat/mod.rs#L164) | [struct](../../server/src/basis/hold/slot.rs#L24) | **Shared.** An empty tree may belong to a live instance. Protect the optional instance and sparse space together. The space owns the generation scope and survives individual material returns. | [H03] [H22] |
| `Position` | — | [struct](../../server/src/basis/hold/storage.rs#L6) | **Shared.** One protected position serves distinct instance, waiting and receipt states. External callers may add it to a lock plan without gaining direct write access. No extra generation is necessary. | [H03] [H02] [H27] [H08] |

[G01]: ../../server/tests/metal/memory/mmu/internal/mapping.rs#L2042 "check_maintenance"
[H01]: ../../server/tests/basis/hold/instance.rs#L44 "publication_and_retirement_keep_one_instance_and_the_original_receipt"
[H02]: ../../server/tests/basis/hold/instance.rs#L207 "final_flat_instance_retires_even_when_no_successor_can_publish"
[H03]: ../../server/tests/basis/hold/instance_reuse.rs#L73 "same_flat_slot_rejects_old_held_at_while_original_returns_are_pending"
[H04]: ../../server/tests/basis/hold/instance_reuse.rs#L152 "delete_rechecks_the_first_remaining_range_after_a_blocked_return_and_an_independent_exit"
[H05]: ../../server/tests/utils/allocator/source.rs#L1073 "flat_transfers_original_disposition_and_preserves_preparations"
[H06]: ../../server/tests/basis/hold/shared.rs#L613 "shared_cell_can_leave_both_flats_after_the_original_cage_retires"
[H07]: ../../server/tests/basis/hold/result.rs#L5 "cancellation_blocks_reuse_until_the_last_waiter_returns"
[H08]: ../../server/tests/basis/hold/result.rs#L28 "only_a_readable_result_survives_settlement_and_waiters_block_acknowledgement"
[H09]: ../../server/tests/basis/hold/result.rs#L59 "exhausted_observers_leave_work_and_the_prior_count_intact"
[H10]: ../../server/tests/care/cage.rs#L19 "flat_maintenance_delivery_preserves_authority_and_holding_identity"
[H11]: ../../server/tests/utils/allocator/source.rs#L1085 "flat_maintenance_drains_reopens_and_releases_the_original_round"
[H12]: ../../server/tests/utils/allocator/source.rs#L3412 "maintenance_copy_preflights_both_real_cells_and_settles_their_original_accesses"
[H13]: ../../server/tests/utils/allocator/source.rs#L3440 "maintenance_copy_rejects_one_shared_edge_slot_without_adopting_either_side"
[H14]: ../../server/tests/utils/allocator/source.rs#L3430 "maintenance_copy_counts_both_disjoint_maximum_holding_paths_and_byte_grants"
[H15]: ../../server/tests/utils/allocator/source.rs#L3419 "maintenance_copy_preserves_both_quiescent_cells_when_nodes_are_insufficient"
[H16]: ../../server/tests/utils/allocator/flat_conversion.rs#L729 "flat_conversion_retains_original_results_and_exact_refunds"
[H17]: ../../server/tests/utils/allocator/flat_conversion.rs#L750 "multiway_conversion_preserves_order_and_refunds_the_original_source"
[H18]: ../../server/tests/utils/allocator/flat_conversion.rs#L739 "replacement_charges_every_output_before_consuming_any_slot"
[H19]: ../../server/tests/utils/allocator/flat_conversion.rs#L889 "conversion_cannot_cancel_an_original_shared_return"
[H20]: ../../server/tests/basis/hold/conversion.rs#L95 "history_rebuilds_both_scopes_without_a_live_slot_or_cell"
[H21]: ../../server/tests/basis/hold/conversion.rs#L58 "replays_only_the_original_result_published_before_failed_discovery"
[H22]: ../../server/tests/basis/hold/recoverable.rs#L8 "exact_group_publishes_empty_recoverable_flat_and_the_actual_delete_owner"
[H76]: ../../server/tests/basis/hold/recoverable.rs#L495 "consent_checks_the_proposed_flat_and_extent_before_first_publication"
[H23]: ../../server/tests/basis/hold/recoverable.rs#L420 "a_short_original_root_preserves_the_entire_private_group"
[H24]: ../../server/tests/basis/hold/content.rs#L400 "decisions_preserve_original_boundaries_and_history_across_reuse"
[H25]: ../../server/tests/basis/hold/recoverable_integration.rs#L93 "candidate_starts_closed_and_original_withdrawal_refunds_its_real_page"
[H26]: ../../server/tests/basis/hold/recoverable_integration.rs#L98 "losing_all_content_history_authority_keeps_the_original_flat_shutting"
[H27]: ../../server/tests/basis/hold/recoverable_integration.rs#L103 "acknowledge_before_candidate_withdrawal_and_reissue_the_same_flat_in_both_modes"
[H28]: ../../server/tests/basis/hold/recoverable_integration.rs#L658 "shared_candidate_withdrawal_uses_original_return_even_after_root_retires"
[H29]: ../../server/tests/basis/hold/recoverable_integration.rs#L843 "restore_consumes_exact_evidence_and_reports_the_original_publication"
[H30]: ../../server/tests/basis/hold/recoverable_integration.rs#L850 "accepted_delete_preserves_the_original_resident_without_live_release"
[H31]: ../../server/tests/basis/hold/recoverable_integration.rs#L864 "revoking_preserve_evidence_does_not_consume_the_delete_head"
[H32]: ../../server/tests/basis/hold/recoverable_integration.rs#L871 "concurrent_delete_and_controlled_release_return_one_resident"
[H33]: ../../server/tests/basis/hold/snapshot.rs#L24 "select_covers_the_half_open_byte_window_without_rounding_past_its_end"
[H34]: ../../server/tests/basis/hold/snapshot.rs#L127 "snapshot_never_redirects_a_read_to_another_owner_or_a_reused_instance"
[H42]: ../../server/tests/basis/mapping/pager/binding.rs#L10 "span_lookup_and_source_withdrawal_preserve_reservation_identity"
[H68]: ../../server/tests/basis/hold/content.rs#L360 "history_search_respects_budget_and_keeps_a_foreign_cursor_intact"
[H69]: ../../server/tests/basis/hold/recoverable_integration.rs#L98 "losing_all_content_history_authority_keeps_the_original_flat_shutting"
[H73]: ../../server/tests/basis/unit/record.rs#L280 "the_same_pool_retains_ended_records_for_inspect_grants"
[H74]: ../../server/tests/basis/copy/mod.rs#L544 "closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation"
[H75]: ../../server/tests/basis/ordinary_ram/control_publication.rs#L13 "control_publication_is_unique_and_original_roots_retire_after_shut"
