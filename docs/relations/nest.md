# Nest declarations

[Method and scope](README.md) · [Test index](witnesses.md) · [Flat](flat.md)

## Follow a View

Read [Map](../../server/src/basis/mapping/view/map.rs#L369) and
[Project](../../server/src/basis/mapping/view/map.rs#L427) together. Map
creates a Memo and its first View. Project borrows the original Memo and
checks the receiving Deck. Both [adopt the access](../../server/src/basis/mapping/view/map.rs#L491)
before linking the View to its two endpoints.

For CPU mappings, continue through [private preparation](../../server/src/custody/internal/view/map.rs#L159),
[refusal](../../server/src/custody/internal/view/map.rs#L319) and the
[native step](../../server/src/custody/internal/view/advance.rs#L60).
[Protection](../../server/src/basis/mapping/view/revision.rs#L117) retains the
current revision and any replacement until the effect is known. Both
[application](../../server/src/basis/mapping/view/revision.rs#L361) and
withdrawal use the [same receiver check](../../server/src/basis/mapping/view/mod.rs#L319).
An interrupted narrowing still owes a result even without a replacement.

[Unproject](../../server/src/basis/mapping/view/retirement.rs#L23) closes one
revision. After native withdrawal, [settlement](../../server/src/basis/mapping/view/retirement.rs#L193)
checks the original effect and finishes the physical access before unlinking
the View. Only the last View settles the Memo.

During [Nest drainage](../../server/src/basis/mapping/mod.rs#L238), a Span can
start closing while a Memo still occupies its range. The [retirement test](../../server/tests/basis/mapping/memo.rs#L396)
keeps that Memo through another step and checks when the Span becomes removable.

## Declaration comparison

The 162 rows cover both revisions. Follow **Before** to the original declaration
and **After** to its replacement. A dash means that name has no declaration
in that revision at the matched position. H links to host tests and G to
RV64 guest checks. A test may exercise several parts of a single transaction.

The row names and section headings preserve the original comparison.
Relative links follow the current code. See [owner paths](migration.md#coordinate-and-owner-paths)
for moved types and methods.

## `address`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Address` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/address.rs#L14) | — | **Removed.** Span, Memo and exclusions share Nest protection. Borrow their layers directly. The former wrapper had no independent issuance, supply or exit. | [H51] [H52] |

## `authority`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `IssueSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/authority.rs#L4) | [struct](../../server/src/basis/mapping/authority.rs#L4) | **Checked input.** The checked issuer needs the Deck, window and actual root. Owning spare entries alone cannot issue a reservation for an arbitrary Nest. | [H36] [G02] |
| `DeriveSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/authority.rs#L10) | [struct](../../server/src/basis/mapping/authority.rs#L10) | **Checked input.** Require a checked parent branch, the same Nest and a narrower or equal window. An observed range cannot authorize derivation. | [H36] [H53] |
| `NestReserve` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/authority.rs#L28) | [struct](../../server/src/basis/mapping/authority.rs#L31) | **Checked input.** Identical addresses may belong to different Nests. One Nest can grant different windows. Match both under a valid parent before reserving. | [H41] [H43] |
| `RevocationProgress` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/authority.rs#L110) | [enum](../../server/src/basis/mapping/authority.rs#L113) | **Observation.** Outstanding work, scan completion and settlement require different next actions. Finding every child does not return native material. | [H53] [H54] |

## `bond`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Bond` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/bond.rs#L19) | [struct](../../server/src/basis/mapping/pager/bond.rs#L21) | **State.** Ordinary reservation can lack a source. Either role can be revoked earlier. Keep both registrations, window, access bound, optional user Deck and route. After handoff, Nest alone must see draining and reject requests. | [H42] [H46] [G13] |
| `Audience` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/bond.rs#L30) | — | **Removed.** Kernel mappings apply to the Nest. A user mapping needs its nominated Deck generation. An optional local key under the original Span captures both cases. | [H46] |
| `Binding` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/bond.rs#L52) | — | **Removed.** Put the Bond directly in an ordinary slot. The Span cannot depart while bound, so a reverse slot number suffices internally. Recheck full key, reverse link and registrations on reentry. | [H42] [H46] |
| `SpanLocator` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/bond.rs#L60) | — | **Removed.** SpanId already contains the original Nest location and generation. Cross-owner settlement cannot supply a second conflicting address. | [H42] [H45] |
| `SourceExit` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/bond.rs#L75) | [enum](../../server/src/basis/mapping/pager/bond.rs#L46) | **Temporary.** Report only the next action. Cancel pending attempts in another Turn, retire the original route if present and detach after both drain. No separate exit phase persists. | [G13] [G07] |

## `completion`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `MemoRetired` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L17) | [struct](../../server/src/basis/mapping/completion.rs#L17) | **Observation.** The receipt must still identify Memo, placement and range after release. A new mapping at the same address cannot answer a historical query. | [H50] [G12] |
| `ViewRetired` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L25) | [struct](../../server/src/basis/mapping/completion.rs#L25) | **Identity.** A View can register at revision one and exit at three. Preserve both. Distinguish interrupted narrowing from no target. Only expansion needs a second access, reconstructed under the verified original Cell. | [G11] [G12] [H65] |
| `MemoRetirement` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L34) | [type](../../server/src/basis/mapping/completion.rs#L58) | **Alias.** Use independent completion for this Memo after all its Views depart. Another mapping's completion cannot settle the group. | [G12] [H51] |
| `ViewRetirement` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L35) | [type](../../server/src/basis/mapping/completion.rs#L59) | **Alias.** Use the same completion mechanism with the registered revision. A single View can finish while siblings keep the Memo live. | [G11] [G12] |
| `ProtectId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L44) | [struct](../../server/src/basis/mapping/completion.rs#L68) | **Identity.** Successive edits on one View need the original View identity and a nonwrapping successor. Applying or withdrawing an older edit cannot settle the next. | [H50] [H56] |
| `ProtectOutcome` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L50) | [enum](../../server/src/basis/mapping/completion.rs#L74) | **Contract.** Both an applied change and a withdrawn change during closure may end with no mapping. The recipient must learn which path occurred. | [H50] [G09] |
| `ProtectCompletion` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L55) | [type](../../server/src/basis/mapping/completion.rs#L79) | **Alias.** Store this edit in an ordinary completion position. Absence of the View cannot imply success. Confirm only the actual outcome. | [H50] [G09] |
| `Completion` | [trait](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L58) | [trait](../../server/src/basis/mapping/completion.rs#L82) | **Shared.** Each terminal value carries its own identity. One projection lets three result families compare their original key without an independently mutable ready key. | [H50] [G12] |
| `State` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L82) | [type](../../server/src/basis/mapping/completion.rs#L106) | **Alias.** Use Outcome for empty, registered key with conditions, and terminal value. No reader persists past acknowledgement to require a separate unregister phase. | [H50] [G11] |
| `Retirement` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/completion.rs#L86) | [struct](../../server/src/basis/mapping/completion.rs#L110) | **Shared.** Three result families can await acknowledgement after object reuse. Reattach with the original key and registration. Confirm the complete result once and preserve it on mismatch. | [H50] [G11] |

## `construction`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FoundingSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L12) | [struct](../../server/src/basis/mapping/construction/mod.rs#L12) | **Checked input.** Issue management only with publication of the Nest and its prepaid fallback close position. Generic issuance cannot bypass their generation and capacity checks. | [H35] [H37] |
| `NestManagement` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L17) | — | **Removed.** The live holding of NestId and its Pend chain supply authority. Check distribution for Deck creation and resolve on close or recovery. A public ID, foreign position or revoked branch fails. | [H35] [H36] |
| `Close` | — | [struct](../../server/src/basis/mapping/construction/mod.rs#L32) | **Shared.** Both close positions bind a prepaid slot to initial issuance. Match position and generation before treating absence as drainage. Only Nest also retains returned directory material. | [H35] [H36] |
| `NestClose` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L30) | [type](../../server/src/basis/mapping/construction/mod.rs#L101) | **Merged.** Specialize close with NestId and the object return slot. Receiving the directory can precede Nest drainage and must leave closure pending. | [H35] [H37] |
| `NestOwner` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L36) | [struct](../../server/src/basis/mapping/construction/mod.rs#L104) | **Material.** The original supplier can close and acknowledge after directory return. Retain generation and prepaid close position. The key supplies storage and rejects an equal generation elsewhere. | [H35] [H38] |
| `NestPublication` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L54) | [struct](../../server/src/basis/mapping/construction/mod.rs#L121) | **Contract.** Return the locator, management holding, revoker and published object together. Their duties diverge immediately, so no additional joint state persists. | [H35] [G02] |
| `NestDestination` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/construction.rs#L151) | [struct](../../server/src/basis/mapping/construction/mod.rs#L184) | **Temporary.** Directory reservation and close position can collide independently. Check both before the first write so failure leaves both available to their constructor. | [H35] [H37] |

## `construction/deck`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `IssueSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L4) | [struct](../../server/src/basis/mapping/construction/deck.rs#L9) | **Checked input.** Only initial Deck issuance can submit management to common root supply. Keep the constructor private to Deck publication after moving it. | [H36] [H35] |
| `FoundingSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L5) | [struct](../../server/src/basis/mapping/construction/deck.rs#L10) | **Checked input.** Joint Nest and first Deck creation must prove one directory delivery. Authority for a preexisting Nest cannot found another. | [H35] [G02] |
| `DeckClose` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L75) | [type](../../server/src/basis/mapping/construction/deck.rs#L14) | **Merged.** Specialize the shared close position with DeckId and an empty payload. Require matching storage. Absence in another directory cannot acknowledge closure. | [H36] [H38] |
| `DeckPublication` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L134) | [struct](../../server/src/basis/mapping/construction/deck.rs#L51) | **Material.** Root supply and long-lived close capacity can fail separately. Check both before initial issue. Closure survives revocation of that grant. Keep this material beside issuance. | [H36] [H35] |

## `deck`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `DeckObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/mod.rs#L23) | [struct](../../server/src/basis/mapping/deck/mod.rs#L22) | **Observation.** The same stage can have a provider or lack one. Return stage and optional location without handing the observer the actual root. | [G02] [H38] |
| `CustodyPosition` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/mod.rs#L31) | [struct](../../server/src/basis/mapping/deck/mod.rs#L30) | **Identity.** Two Decks can use the same local root number. Keep that number internally and include the exact Deck when exposing the position. | [G03] [G14] |
| `Decks` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/mod.rs#L44) | [struct](../../server/src/basis/mapping/deck/mod.rs#L43) | **Shared.** Directory, links and members exhaust separately. Restrict mutation of the three ordinary tables to Deck operations that check parentage and attached edges. Preserve the rotating cleanup position. | [H66] [H62] [G02] |
| `Deck` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/mod.rs#L74) | [struct](../../server/src/basis/mapping/deck/mod.rs#L85) | **State.** A Deck can have members without a native root or a root without runners. Prepared and published members both block reclamation. Only published members enter the audience. Keep separate endpoint lists. | [H66] [H64] [H63] [H67] |
| `DeckLocator` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/mod.rs#L203) | — | **Removed.** DeckId already carries the parent Nest position and generation. The local directory key completes the lookup without another Nest locator. | [H38] [H46] |

## `deck/authority`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `DeriveSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L17) | [struct](../../server/src/basis/mapping/deck/authority.rs#L14) | **Checked input.** Root issuance cannot substitute for derivation. Produce the child witness only after parent, Deck and rights inclusion checks. | [H36] |
| `DeckOperation` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L23) | [enum](../../server/src/basis/mapping/deck/authority.rs#L20) | **Contract.** Inspection, closure, execution admission and address edits imply different powers. Enumerate the valid units of a permission set. | [H36] [G13] |
| `DeckRights` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L36) | [struct](../../server/src/basis/mapping/deck/authority.rs#L33) | **Contract.** Checked sets support combinations and subset derivation. One choice cannot grant inspection plus recovery. An arbitrary integer could skip validation. | [H36] [G13] |
| `DeckPermit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/authority.rs#L68) | [struct](../../server/src/basis/mapping/deck/authority.rs#L65) | **Checked input.** Two Decks can grant the same rights. Match the whole permit and live branch. Neither a recovery attempt nor a View grants inspection. | [H36] [G13] |

## `deck/gate`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `DeckGate` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/gate.rs#L3) | — | **Removed.** Keep stage and prepared and published counts on the Deck. Share parent and child transition rules while preserving independent counts and the first rejection. | [H63] [H64] |

## `deck/index`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `DeckStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/index.rs#L5) | [type](../../server/src/basis/mapping/deck/index.rs#L5) | **Merged.** Use ordinary directory generations and free links. Return must preserve generation history and remain possible when new positions run out. | [H38] [H37] |
| `DeckIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/index.rs#L21) | — | **Removed.** Use ordinary table occupancy and keys. Retain only a separate next scan position so a blocked entry cannot monopolize the first step. | [G02] [H66] |

## `deck/link`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Stage` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/link.rs#L13) | — | **Removed.** One monotone flag marks individual withdrawal. The Deck supplies group closure. Neither fact proves native return, so avoid copying the parent stage along the chain. | [H66] [H38] |
| `Link` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/link.rs#L19) | [struct](../../server/src/basis/mapping/deck/link.rs#L15) | **State.** Sources can withdraw independently from one Deck. Match source, issuance and pinned parent slot. Keep actual registration and neighbors through provider return. | [H66] [H38] |
| `Entry` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/link.rs#L39) | — | **Removed.** Ordinary slots own vacancy and free links. Only the source issues its actual generation. A pool index cannot replace it. | [H38] [H66] |
| `LinkStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/link.rs#L45) | [type](../../server/src/basis/mapping/deck/link.rs#L43) | **Merged.** Use ordinary fixed supply. Exhaustion rejects another link without blocking existing links or their removal. | [H38] [H66] |
| `Links` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/link.rs#L59) | — | **Removed.** Let slots own allocation and values. Deck endpoints and edges carry membership order. No second array or free head remains. | [H66] [H38] |

## `deck/seat`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Member` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/seat.rs#L11) | [struct](../../server/src/basis/mapping/deck/seat.rs#L13) | **State.** An enumerable member must identify its Unit. Private reservations stay off the public list. A published member prevents Deck reuse, so a local parent slot suffices internally. | [H62] [H46] |
| `MemberStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/seat.rs#L18) | [type](../../server/src/basis/mapping/deck/seat.rs#L21) | **Merged.** Supply the common fixed generational table once. Reinstallation cannot replace existing members. Without supply only counts are available. | [H62] [H64] |
| `Members` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/seat.rs#L32) | [type](../../server/src/basis/mapping/deck/seat.rs#L23) | **Merged.** Use table occupancy through reservation, publication, cancellation and exit. Directory indices cannot bypass generation and Unit checks. | [H62] [H64] |
| `Seats` | — | [enum](../../server/src/basis/mapping/deck/seat.rs#L30) | **State.** Count-only and enumerable supply offer different evidence. Table occupancy includes private reservations. Without a table retain the parent total. Export either a verified published list or the published count. | [H62] [H63] [H64] |
| `Seat` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/seat.rs#L296) | [struct](../../server/src/basis/mapping/deck/seat.rs#L315) | **Material.** The Unit owns one noncopyable seat until exit. Keep the Deck and optional member key. The departing Unit supplies its identity to release the count exactly once. | [H62] [H63] |
| `PreparedSeat` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/deck/seat.rs#L304) | [struct](../../server/src/basis/mapping/deck/seat.rs#L323) | **Material.** A private reservation can be cancelled or published once. Bind Unit, Deck and optional reserved entry so another Unit cannot spend it or expose it early. | [H64] [H62] |

## `error`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `DeliveryError` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/error.rs#L20) | [enum](../../server/src/basis/mapping/pager/delivery/mod.rs#L42) | **Contract.** `pager::delivery::Error` distinguishes a full queue, which permits retry. Closure blocks publication and sequence exhaustion is final. Preserve Cage, authority and acquisition failures without importing mapping errors. | [H47] [H48] [H49] |
| `Error` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/error.rs#L43) | [enum](../../server/src/basis/mapping/error.rs#L21) | **Contract.** Distinguish wrong scope, departure, conflict, retry and provider failure. A peer revision mismatch must preserve the original preparation and request. | [H36] [H38] [G07] [G15] |

## `exclusion`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Exclusion` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/exclusion.rs#L8) | [struct](../../server/src/basis/mapping/exclusion.rs#L8) | **State.** The exclusion must still reject overlap until settlement after the View leaves. Current mappings cannot reconstruct its original generation, range and source. | [H52] [G10] |
| `ExclusionStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/exclusion.rs#L14) | — | **Removed.** Borrow empty optional slots. Nest checks every element and rejects prefilled or repeated installation. No second capacity or publication right exists. | [H52] [G10] |

## `identity`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `EntryId` | — | [struct](../../server/src/basis/mapping/identity.rs#L53) | **Shared.** Share typed issuance across directories. Record types distinguish key spaces without owning a copy. Attachment and fault registrations still identify the relation they protect. | [H72] [H36] [H45] [H39] |
| `NestId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L10) | [type](../../server/src/basis/mapping/identity.rs#L11) | **Merged.** Specialize EntryId with the original storage location. A generation alone matches foreign storage. An address alone matches a successor. A key cannot replace an independent storage borrow. | [H36] [H45] |
| `DeckId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L17) | [type](../../server/src/basis/mapping/identity.rs#L122) | **Merged.** Scope a directory key to Nest. Different Decks can coexist and a directory position can be reused. Old authority must not follow a replacement. | [H72] [H36] [H46] |
| `QualificationId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L35) | [struct](../../server/src/basis/mapping/identity.rs#L126) | **Identity.** Several sources may share a permanent admission scope. Closing it affects all of them. Neither a control slot nor a current link identifies the whole scope. | [G03] [G10] |
| `PierId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L39) | [struct](../../server/src/basis/mapping/identity.rs#L130) | **Identity.** Control positions within one qualification attach and return separately. Matching qualification alone could return material to another source. | [H66] [G10] |
| `LinkId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L53) | [struct](../../server/src/basis/mapping/identity.rs#L144) | **Identity.** Both endpoints can survive detach and reattach. Check the source-issued association generation alongside both endpoints to reject a late acknowledgement. | [H38] [H66] |
| `NestLocator` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/identity.rs#L71) | [struct](../../server/src/basis/mapping/identity.rs#L162) | **Checked input.** Match independently borrowed storage with the requested generation. Following the key alone could redirect a foreign lookup. Storage alone admits stale generations. This locator grants no operation. | [H36] [H38] [H39] |

## `memo`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `MemoSource` | [trait](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L23) | — | **Removed.** The CPU editor checks the actual mapping source. One selection determines range, extra authority, privilege and recovery publication. Remove the dynamic Nest interface and parallel MapInput. | [G15] [G16] [G17] |
| `MemoId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L35) | [type](../../server/src/basis/mapping/memo.rs#L19) | **Merged.** Scope the Memo position and generation to Nest. Reusing the range after settlement cannot transfer the old receipt. | [H72] [H51] [H50] |
| `Placement` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L45) | — | **Removed.** An address is independent or fully inside one Span. Accept an optional SpanId and recover the parent from the range start. Overlap checks on reservation and release preserve uniqueness. | [H51] [H43] |
| `MemoObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L164) | [struct](../../server/src/basis/mapping/memo.rs#L120) | **Observation.** Return range, parent, slice and generation for projection checks. Addresses can acquire different physical targets. Recheck View and authority after leaving the lock. | [H51] [H56] [H50] |
| `Memo` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L171) | [struct](../../server/src/basis/mapping/memo.rs#L128) | **State.** Multiple Deck Views can share one address. Keep the Memo after the first exits and stop projections when all are unloading. The first linked View supplies the Cell. Retain range, offset, membership, closure, unloading and receiver. | [H59] [H58] [H57] |
| `ProjectGate` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L183) | — | **Removed.** Explicit closure and the unloading subset stay on the Memo. Membership already yields how many Views can still serve. No separate gate dispatch remains. | [H59] [H58] [H57] |
| `MemoStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L274) | [type](../../server/src/basis/mapping/memo.rs#L225) | **Merged.** Use one supplied range entry per address relationship regardless of View count. Empty virtual address space consumes no proportional table. | [H51] [H44] |
| `MemoIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/memo.rs#L288) | — | **Removed.** Lane stores Memo directly. Nest protection serializes conflicts and delivery. Use local keys only after verifying parent generation. | [H51] [H53] |

## Module root

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Phase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L64) | [enum](../../server/src/basis/mapping/mod.rs#L63) | **Shared.** Nest and Deck share live, closing and draining phases. Existing execution may outlast closure. Dismantling must wait for the last seat, so a single bit loses a necessary interval. | [H63] [G02] [H36] |
| `Progress` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L71) | — | **Removed.** Share the pending or retired answer with Copy. Outstanding use or return stays with the original owner. The answer carries neither authority nor material. | [G02] [H38] |
| `Observation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L77) | [struct](../../server/src/basis/mapping/mod.rs#L92) | **Observation.** Vacancy, active phase and retained seat count vary separately. Read the exact generation and either seat supply without occupying a seat. | [H35] [H37] [H64] |
| `NestStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L99) | [struct](../../server/src/basis/mapping/mod.rs#L119) | **Capacity.** Long-lived storage keeps protection and supply. After departure it must still reject stale generations, preserve unconfirmed history and prevent directory reinstallation. | [H35] [H37] [H39] |
| `State` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L106) | [struct](../../server/src/basis/mapping/mod.rs#L126) | **State.** One lock protects address conflicts, issuance and cross-table commit. Requests and history may outlive a Nest. Clearing all state would discard these obligations and issuance limits. | [H37] [H39] [H51] |
| `Entry` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L114) | — | **Removed.** LocalPosition keeps the last generation. Its optional current value indicates occupancy, eliminating generation copies to and from the object. | [H37] [H35] |
| `Domain` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L136) | — | **Removed.** Store an explicit domain when supplied and otherwise use the native root range. The parent still decides whether an existing reservation can proceed during closure. | [H35] [G02] |
| `Nest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/mod.rs#L148) | [struct](../../server/src/basis/mapping/mod.rs#L138) | **State.** The current incarnation owns its management root, explicit domain and stage. An empty address tree cannot prove retirement. Storage supplies identity and Decks supply retention counts. | [H35] [G02] [H63] |

## `qualification`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Phase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/qualification.rs#L11) | — | **Removed.** A permanent qualification closes once and cannot reissue. One flag distinguishes its two possible states. | [G03] [G14] |
| `Qualification` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/qualification.rs#L18) | [struct](../../server/src/basis/mapping/qualification.rs#L12) | **Checked input.** Multiple sources share admission. Recheck it with the View or attachment under joint protection. Returning the last item cannot reopen a closed qualification. | [G03] [G10] |

## `recovery`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RecoveryState` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/mod.rs#L25) | [struct](../../server/src/basis/mapping/pager/mod.rs#L31) | **State.** `Pager` owns the binding and request tables. Bound sources, retryable requests and occupied recovery mappings exhaust separately. Acknowledging a request can free its slot while its Memo remains. Counting requests alone would overcommit mappings. | [H42] [H40] [G15] |
| `OriginSlot` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/mod.rs#L43) | — | **Removed.** A live Memo retains parent Span and slice. The Span keeps its Bond fixed. Recheck address and source without issuing another origin directory position. | [G15] [G17] [G16] |
| `Origin` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/mod.rs#L46) | — | **Removed.** Check current residence through the original window, range and retained slice. Each request keeps its publication in history. Current bytes cannot answer a past result. | [G15] [G16] [H61] |
| `RecoveryStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/mod.rs#L107) | [type](../../server/src/basis/mapping/pager/mod.rs#L65) | **Merged.** Supply one ordinary slot per retained source. Ordinary reservations consume none. Unbinding returns the slot separately. | [H42] [H46] |
| `RecoveryObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/mod.rs#L120) | [struct](../../server/src/basis/mapping/pager/mod.rs#L68) | **Observation.** Report the original Span, Flat, page range and rights bound. The caller still needs a live registration and current audience eligibility. | [H42] [H46] [G17] |

## `recovery/delivery`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `IssueSeal` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L12) | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L15) | **Checked input.** Only the original management issuer can publish either queue direction. Spare capacity cannot root or extend authority for an arbitrary queue. | [H47] [G04] |
| `Push` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L51) | [type](../../server/src/basis/mapping/pager/delivery/mod.rs#L71) | **Merged.** Specialize the common permit for sending. Only the sender can register a persistent route, even when a receiver names the same queue. | [H47] [G04] |
| `Pull` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L55) | [type](../../server/src/basis/mapping/pager/delivery/mod.rs#L72) | **Merged.** Specialize the same permit for receiving. Only a valid receiver may claim the original head. | [G05] [H49] |
| `Permit` | — | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L67) | **Shared.** A permanent queue never reopens. A typed direction and reference to that queue suffice for both permits. Using either still requires its grant. | [H47] [G06] |
| `MessageId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L60) | — | **Removed.** Only the open head can be claimed. Its number is the receive count plus one. Closure permits holes but stops further claims and appends. No per-message issuance is needed. | [G05] [H48] |
| `Claim` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L65) | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L77) | **Identity.** Releasing a claim allows another claim on the same head. Match queue and nonwrapping claim generation so a delayed release cannot consume that claim or a later message. | [G05] [G06] |
| `Message` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L70) | — | **Removed.** Store notices directly in the ring. Cumulative counts give positions and the head gives its number. Exhausting the tail sequence still permits receiving existing notices. | [G05] [H48] |
| `Storage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L75) | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L82) | **Capacity.** A queue can run out of notices while routes remain free. Supply separate arrays together. Releasing one resource cannot refund the other. | [H47] [G04] [G06] |
| `QueuePhase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L94) | — | **Removed.** Use Outcome for unpublished, operating and permanently closed. Closure stops new operations while claims, messages and routes still require cleanup. | [H49] [H47] |
| `State` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L100) | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L102) | **State.** Many notices can coexist with one claim. Send and receive counts determine tail and head. Claim generations exhaust independently. Serialize issuance and occupancy, allowing holes only during cleanup. | [H47] [H48] [G05] |
| `Queue` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L110) | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L116) | **Capacity.** Stable queue storage supplies the claim and permit namespace. Caller-funded notice and route capacity can drain independently after closure. | [H47] [H49] [G06] |
| `Owner` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L112) | [type](../../server/src/basis/mapping/pager/delivery/mod.rs#L124) | **Merged.** Parameterize common custody for publication and final return. Preserve the linear owner's material even if publication fails. | [H47] [G06] |
| `Close` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L118) | [type](../../server/src/basis/mapping/pager/delivery/mod.rs#L126) | **Merged.** Use the same reference with a distinct close role. It can close, rediscover the claim and drain after the publisher exits. Neither role can be copied or interchanged. | [H49] [G06] |
| `Custody` | — | [struct](../../server/src/basis/mapping/pager/delivery/mod.rs#L119) | **Shared.** One split yields two noncopyable roles. Each needs its direction and queue location without another state record or counter. | [H47] [G06] |
| `PublishedQueue` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L122) | [type](../../server/src/basis/mapping/pager/delivery/mod.rs#L129) | **Merged.** Reuse Issuer for the matching Cage publication and queue. Each direction needs the original issuance scope. A management observation or receive permit cannot create that relationship. | [H47] [G06] [H73] [H74] [H75] |
| `Vacancy` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L128) | — | **Removed.** Compute tail availability under joint protection before committing the request and appending. No vacancy crosses Turns or needs separate cancellation. | [G04] [G07] |

## `recovery/delivery/route`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RouteUse` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/route.rs#L12) | — | **Removed.** The Bond owns the only live registration. The queue stores SpanId to recheck source, queue and slot at Nest. Two owning registrations could return the same obligation twice. | [G04] [G07] |
| `FaultRoute` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/route.rs#L42) | [struct](../../server/src/basis/mapping/pager/delivery/route.rs#L38) | **State.** A route can close or change while its source survives. Retain grant registration and reverse queue position. Discovery copies location only. Revalidate exact registration and closure on commit. | [G04] [G07] |

## `recovery/fault`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `FaultTarget` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/fault.rs#L23) | [struct](../../server/src/basis/mapping/pager/fault.rs#L62) | **Temporary.** Carry the chosen logical target, route and qualification across native inspection. An address alone misses rerouting or closure. Derive Deck and privilege from terms and binding. | [G07] [G08] |
| `FaultCandidate` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/fault.rs#L30) | — | **Removed.** First resolution supplies terms and the native range. Recheck exact source, audience and coverage on return. A separate candidate wrapper has no remaining duty. | [G08] [G17] |
| `FaultAdmission` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/fault.rs#L134) | [type](../../server/src/basis/mapping/pager/fault.rs#L191) | **Merged.** Use common admission with fault target and actual Deck grant. Check queue capacity before jointly registering and delivering. Ordinary requests cannot produce half a fault. | [G04] [G07] |
| `FaultRetry` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/fault.rs#L170) | [type](../../server/src/basis/mapping/pager/fault.rs#L237) | **Merged.** Reuse admission with the original notice. Discover the route with the request and recheck its registration at commit. A rerouted retry must reject an old plan. | [G04] [G07] |
| `FaultNotice` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/delivery/mod.rs#L20) | [struct](../../server/src/basis/mapping/pager/fault.rs#L35) | **Observation.** Notices may outlive requests. The attempt supplies the parent for two local keys. Preserve trap evidence, occupancy, instruction address and deadline. Cause determines access. The declaration moved from delivery. | [G05] [G07] [G08] |

## `recovery/request`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `RecoveryRequestId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L18) | [type](../../server/src/basis/mapping/pager/request.rs#L22) | **Merged.** Resolve through original Nest, request slot and generation. Addresses and page numbers recur. Observers may still refer to the previous occupant. | [H72] [H39] [H40] |
| `RecoveryAttempt` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L21) | [struct](../../server/src/basis/mapping/pager/request.rs#L25) | **Identity.** Retry can issue within one live request. Advance attempt number independently. Reject stale publication while allowing old observers to return to the original request. | [H39] [G04] |
| `RecoveryAddress` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L27) | [struct](../../server/src/basis/mapping/pager/request.rs#L73) | **Contract.** One address can admit different operations depending on Deck, reservation and access. Check complete terms under protection before reducing them to local keys. | [G08] [H43] [G17] |
| `RecoveryInput` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L35) | [struct](../../server/src/basis/mapping/pager/request.rs#L81) | **Contract.** The same page may arrive with a stale holding, publication or wrong preparation. Compare each original input to distinguish exact replay from conflict. | [G15] [G16] |
| `RecoveryDecision` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L42) | [enum](../../server/src/basis/mapping/pager/request.rs#L88) | **Observation.** Pending, cancelled and published require different retry and confirmation actions. Preserve input, View and publication revision even when the mapping later disappears. | [G16] [H39] [G15] |
| `PublicationResult` | — | [type](../../server/src/basis/mapping/pager/request.rs#L100) | **Alias.** Represent cancellation without input and publication with its result. Deck supplies Nest and the holding supplies Flat. Keep the View position and original revision independently. | [G16] [G15] |
| `Request` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L53) | [struct](../../server/src/basis/mapping/pager/request.rs#L105) | **State.** A request can outlive Nest. Pending work retains registration. Decision can precede return. Retain terminal history after return. Address cannot recover attempt, delivery duty, registrations or reader count. | [H39] [H40] [G18] |
| `Position` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L87) | — | **Removed.** Delegate occupancy, issuance and terminal generation quarantine to the ordinary table. Reuse preserves issuance history and rejects old attempts and foreign terms. | [H40] [H39] |
| `RecoveryRequests` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L110) | [type](../../server/src/basis/mapping/pager/request.rs#L187) | **Merged.** Supply the request table without a second origin history slot per entry. Its capacity still bounds occupied recovery mappings after individual requests return. | [H39] [H40] [G15] |
| `RequestAdmission` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L507) | — | **Removed.** Direct and first fault admission share source, reservation registration and live Deck holding. The origin decides delivery. Direct callers cannot set a delivered flag. | [G04] [G15] |
| `Retry` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/recovery/request.rs#L578) | — | **Removed.** Retry uses the existing registration without new grants. Share temporary input, check request before reservation registration and recheck the original attempt at commit. | [H39] [G04] |
| `Admission` | — | [struct](../../server/src/basis/mapping/pager/request.rs#L535) | **Shared.** Carry source and reservation registration into joint validation. New work brings a holding and retry a registration. Only fault retry needs notice and route location. | [G04] [G07] [H39] |
| `RequestOrigin` | — | [trait](../../server/src/basis/mapping/pager/request.rs#L518) | **Shared.** Derive both participants and delivery obligation from the input. Use target for first fault, notice for redelivery and borrowed terms or attempt for direct calls. Remove an independently selectable delivery flag. | [G04] [G07] |

## `region`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Region` | [trait](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/region.rs#L16) | — | **Removed.** Position and range interfaces suffice. Nest verifies parentage. Span and Memo need no second issuance contract. | [H51] [H45] |
| `Regions` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/region.rs#L20) | — | **Removed.** Both layers use Lane and actual generational tables. Keep scan starts with the Nest or Span conducting that scan so a blocked item cannot stop later work. | [H51] [H44] |

## `span`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `SpanId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L19) | [type](../../server/src/basis/mapping/span.rs#L17) | **Merged.** Equal slot and generation in another Nest still identify a foreign reservation. Use the parent and typed local key, including on authority registration. | [H72] [H45] [H51] |
| `SpanPhase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L22) | [enum](../../server/src/basis/mapping/span.rs#L26) | **Contract.** Closure immediately stops new mappings. The interval remains reserved until old material and registrations drain. A Span without Views can still be closing. | [H41] [H53] |
| `SpanObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L28) | [struct](../../server/src/basis/mapping/span.rs#L32) | **Observation.** A guarded prefix may prevent mapping part of a reservation. Report full range, mappable suffix and phase. Derive both ranges from one end. | [H41] [H43] |
| `Source` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L36) | — | **Removed.** Fix the optional source position at reservation. The matching Bond determines liveness. Withdrawal leaves the original admission rule intact even if another Span takes the source position. | [H42] [G17] |
| `Span` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L42) | [struct](../../server/src/basis/mapping/span.rs#L39) | **State.** A Span without Memos can still protect pages, retain a registration or source and be closing. Keep its bounds, phase, registration and scan position. The directory supplies identity. | [H43] [H42] [H44] |
| `SpanStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L68) | [type](../../server/src/basis/mapping/span.rs#L78) | **Merged.** Supply one ordinary interval entry per reservation. Reuse with a new generation keeps sparse space independent of page count. | [H45] [H41] |
| `SpanIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/span.rs#L82) | — | **Removed.** The interval tree and generational table already provide unique positions, conflict checking and address successors. The wrapper held no separate obligation. | [H45] [H44] |

## `view`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `EffectPosition` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L37) | [type](../../server/src/basis/mapping/view/mod.rs#L40) | **Merged.** Across Turns match the complete View key and native slot as a pair. The Deck binding supplies ownership. A path without a native provider needs no dummy slot. | [H55] [H71] |
| `ViewPhase` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L44) | [enum](../../server/src/basis/mapping/view/mod.rs#L43) | **Contract.** Unsynchronized installation, live access, pending changes and withdrawal accept different actions. Project them from ViewStage without handing out material. | [H70] [G03] [H53] |
| `ViewProgress` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L52) | [enum](../../server/src/basis/mapping/view/mod.rs#L51) | **Contract.** A synchronized View still owns access. A retired View has returned it. Both end the current advance, so a single success bit loses the distinction. | [G03] [H55] [H58] |
| `ViewStage` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L62) | [enum](../../server/src/basis/mapping/view/mod.rs#L62) | **Shared.** Removal can interrupt a rights change. Keep target material through completion or withdrawal. Use the same shape for ownership and observation. Narrowing differs from no target. | [H56] [H57] [H70] |
| `ViewId` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L122) | [struct](../../server/src/basis/mapping/view/mod.rs#L154) | **Identity.** A Memo can project to several Decks and later reproject to the same one. Keep both endpoints under one parent and the View's own local generation. | [H55] [G15] [H65] |
| `ViewObservation` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L153) | [struct](../../server/src/basis/mapping/view/mod.rs#L210) | **Observation.** Return range, position, access, revision and stage together. Derive the target revision from the next generation. Narrowing means read. Expansion needs a second local access in the same Cell. | [H70] [G11] [G12] |
| `Installation` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L167) | — | **Removed.** Use ControlFlow to suspend a native installation at its original slot or continue with the optional completed slot. An unsynchronized effect cannot become usable early. | [G02] [G03] |
| `View` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L172) | [struct](../../server/src/basis/mapping/view/mod.rs#L246) | **State.** Views of one mapping may differ in access, progress, revision and return duties. Keep both memberships, current material, pending work and local effect. Memo owns range and bytes. | [H59] [H58] [H57] [H56] |
| `ViewEdit` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L297) | [struct](../../server/src/basis/mapping/view/mod.rs#L366) | **Temporary.** First removal must update View and Memo unloading count together. Borrow them and the matching Span directory for one Turn. Read range from Memo and derive placement and usable stack extent on demand. | [H58] [H59] [H43] |
| `ProjectRequest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L330) | [struct](../../server/src/basis/mapping/view/map.rs#L244) | **Checked input.** Even for one Memo the caller must supply Deck, rights and holding. Match parents before shortening the Deck key. Recheck the original grant before publication. | [H36] [G15] [G14] [G18] |
| `ProjectPosition` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/mod.rs#L343) | [struct](../../server/src/basis/mapping/view/map.rs#L280) | **Checked input.** Borrow the original Project request across native preparation. Recheck the observed Memo and Span registration together. Use only the View key selected under the final Turn. | [G15] [G18] |

## `view/admission`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `PierAudience` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/admission.rs#L19) | — | **Removed.** The actual Cell audience, Pier and Link define admission. Check them directly with the ordinary audience instead of forwarding membership through another type. | [G10] [G14] |
| `ProtectionSnapshot` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/admission.rs#L113) | — | **Removed.** One revision admits one target. Completion changes revision and withdrawal freezes the existing target. Stage plus revision detects a new or completed edit without copying target rights and access. | [H61] [H60] |
| `ViewAdmission` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/admission.rs#L132) | [struct](../../server/src/basis/mapping/view/admission.rs#L77) | **Temporary.** Carry original View, Cell position, registrations, revision, stage and qualification until joint validation. Closure may still require return. A replacement registration cannot settle the old one. | [H61] [G03] [G18] |
| `DeckViews` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/admission.rs#L339) | [struct](../../server/src/basis/mapping/view/admission.rs#L298) | **Temporary.** Bounded execution admission checks the full group. Include the caller's qualification even with zero Views. Recheck count, exact positions and phases together in one Turn. | [G03] [G02] [G01] |

## `view/buffer`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `BufferPosition` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/buffer.rs#L18) | [type](../../server/src/basis/mapping/view/buffer.rs#L17) | **Merged.** A short buffer must detect an edit between copies. Pair View identity and revision. Each copy still checks audience, byte coverage and access. | [G08] [G17] |

## `view/index`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `Members` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L13) | — | **Removed.** Share the endpoint membership mechanism. Drain requires both an empty head and a zero count. Neither check suffices on its own. | [H59] [H67] |
| `Links` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L55) | — | **Removed.** Use ordinary neighbors independently for each chain. Internal links address retained slots. Keys crossing a protection boundary still need generations. | [H59] [H58] |
| `ViewRecord` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L60) | — | **Removed.** Publication and removal change both chains together. Store neighbors on the View itself and remove its one-to-one wrapper. | [H59] [H55] |
| `ViewStorage` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L72) | [type](../../server/src/basis/mapping/view/mod.rs#L33) | **Merged.** Supply an ordinary generational table of actual Views. Capacity tracks live relationships and reuse rejects the previous generation. | [H55] [H59] |
| `Bank` | [type](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L84) | — | **Removed.** The sole generational table now stores View directly. The former record layer no longer needs a second table name. | [H55] [H59] |
| `ViewIndex` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/index.rs#L86) | — | **Removed.** Nest locks both endpoints and the View to update membership. A separate table wrapper could prove neither common scope nor an independent lifetime. | [H59] [H55] |
| `Views` | — | [type](../../server/src/basis/mapping/view/mod.rs#L31) | **Alias.** Borrow the supplied generation table with one entry per View. Reuse its lookup and ordinary endpoint operations. | [H58] [H59] [H55] |
| `ViewPositions` | — | [type](../../server/src/basis/mapping/view/mod.rs#L36) | **Alias.** The result already names the exact Deck. Retain Memo and View local positions with generations to reconstruct the earlier result after sequential reuse. | [G15] [G18] |

## `view/revision`

| Declaration | Before | After | Reason | Checks |
| --- | --- | --- | --- | --- |
| `ProtectRequest` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/revision.rs#L23) | [struct](../../server/src/basis/mapping/view/revision.rs#L26) | **Checked input.** The same revision may receive a request to stay read-only or expand. Fix the selected rights, grant and completion receiver before joint admission. | [H60] [G09] [G06] |
| `Change` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/revision.rs#L46) | — | **Removed.** Current and requested rights determine whether access can stay. Check the pair and required new material before admission. No extra change tag is needed. | [H60] [G12] |
| `RevisionAccess` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/revision.rs#L438) | — | **Removed.** The View owns the only current revision, rights and access. The former wrapper was never issued, handed off or returned independently. | [H60] [H56] |
| `TargetAccess` | [enum](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/revision.rs#L444) | — | **Removed.** An optional new access distinguishes expansion from in-place narrowing inside a pending edit. The outer stage still distinguishes narrowing from no edit. | [H57] [G12] |
| `Protection` | [struct](https://github.com/shuyra-arche/limen/blob/6ac762a37f20b9bce66c1873b52665f3a1566271/server/src/basis/nest/view/revision.rs#L449) | [struct](../../server/src/basis/mapping/view/revision.rs#L401) | **Material.** Native synchronization can span Turns. Retain the new access and optional completion destination until resolution. Derive the target revision and narrowing rights. Reject progression past the last generation. | [G09] [H56] [H57] [G12] |

[G01]: ../../server/tests/metal/memory/mmu/internal/mapping.rs#L2042 "check_maintenance"
[G02]: ../../server/tests/basis/mapping/zero_native.rs#L45 "check"
[G03]: ../../server/tests/basis/mapping/installation.rs#L136 "check_closed_qualification"
[G04]: ../../server/tests/basis/mapping/pager/delivery.rs#L184 "check_delivery"
[G05]: ../../server/tests/basis/mapping/pager/delivery.rs#L507 "check_fifo"
[G06]: ../../server/tests/basis/mapping/pager/delivery.rs#L649 "retire_delivery"
[G07]: ../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L225 "check_deliveries"
[G08]: ../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L746 "check_user"
[G09]: ../../server/tests/metal/memory/mmu/riscv64/internal/owned/distinct.rs#L708 "protect_during_close"
[G10]: ../../server/tests/metal/memory/mmu/riscv64/internal/owned/shared_device.rs#L13 "check"
[G11]: ../../server/tests/metal/memory/mmu/internal/mapping.rs#L485 "check_translations"
[G12]: ../../server/tests/metal/memory/mmu/internal/mapping.rs#L3421 "check_expansion_retirement"
[G13]: ../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L70 "start"
[G14]: ../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L181 "check"
[G15]: ../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L463 "check_publication"
[G16]: ../../server/tests/metal/memory/mmu/internal/shared_recovery.rs#L221 "exercise"
[G17]: ../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L336 "check_user_publication"
[G18]: ../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L412 "check_cancelled_wait"
[H35]: ../../server/tests/basis/mapping/construction.rs#L53 "management_shortage_preserves_publication_and_returned_origin_recovers_root"
[H36]: ../../server/tests/basis/mapping/construction.rs#L183 "deck_issue_and_derivation_settle_the_original_typed_pool"
[H37]: ../../server/tests/basis/mapping/construction.rs#L427 "exhausted_storage_rejects_publication_and_late_directory_installation"
[H38]: ../../server/tests/basis/mapping/link.rs#L13 "close_rechecks_both_original_endpoints_before_touching_a_reused_position"
[H39]: ../../server/tests/basis/mapping/pager/recovery_attempt.rs#L68 "retry_keeps_observers_but_rejects_stale_attempts_and_reused_slots"
[H40]: ../../server/tests/basis/mapping/pager/recovery_attempt.rs#L249 "exhausted_request_identity_skips_only_its_own_position"
[H41]: ../../server/tests/basis/mapping/span.rs#L21 "span_shutdown_does_not_release_the_reserved_range"
[H42]: ../../server/tests/basis/mapping/pager/binding.rs#L10 "span_lookup_and_source_withdrawal_preserve_reservation_identity"
[H43]: ../../server/tests/basis/mapping/span.rs#L61 "guard_occupies_the_span_but_never_authorizes_a_leaf"
[H44]: ../../server/tests/basis/mapping/pager/binding.rs#L68 "blocked_retirement_keeps_its_range_and_advances_past_reused_slots"
[H45]: ../../server/tests/basis/mapping/span.rs#L83 "span_slots_keep_local_generations_across_real_nest_republication"
[H46]: ../../server/tests/basis/mapping/pager/bond.rs#L6 "an_appointed_user_deck_cannot_follow_a_reused_position_or_a_foreign_parent"
[H47]: ../../server/tests/basis/mapping/pager/delivery_publication.rs#L13 "rejected_queue_publication_keeps_owner_and_both_roles_share_one_origin"
[H48]: ../../server/tests/basis/mapping/pager/delivery_publication.rs#L102 "the_last_notice_never_reopens_the_sequence_after_receive"
[H49]: ../../server/tests/basis/mapping/pager/delivery_publication.rs#L118 "closing_a_private_queue_permanently_withdraws_publication"
[H50]: ../../server/tests/basis/mapping/memo.rs#L77 "completion_preserves_only_the_exact_original_projection_and_revision"
[H51]: ../../server/tests/basis/mapping/memo.rs#L115 "a_retained_interval_cannot_gain_lose_or_exchange_its_parent"
[H52]: ../../server/tests/basis/mapping/memo.rs#L191 "supplied_capacity_cannot_import_a_fabricated_exclusion"
[H53]: ../../server/tests/basis/mapping/memo.rs#L223 "a_revoked_span_visits_only_its_own_retained_memos_without_starvation"
[H54]: ../../server/tests/basis/mapping/memo.rs#L278 "revocation_needs_no_memo_supply_for_an_unmapped_span"
[H55]: ../../server/tests/basis/mapping/memo.rs#L292 "pending_native_edit_retains_material_and_refuses_a_reused_position"
[H56]: ../../server/tests/basis/mapping/lifecycle.rs#L9 "protection_commit_returns_the_original_material"
[H57]: ../../server/tests/basis/mapping/lifecycle.rs#L35 "memo_closure_keeps_interrupted_protection_until_settlement"
[H58]: ../../server/tests/basis/mapping/lifecycle.rs#L88 "removing_the_last_view_closes_admission_before_retirement"
[H59]: ../../server/tests/basis/mapping/lifecycle.rs#L106 "removing_the_first_view_keeps_the_next_admitted_member"
[H60]: ../../server/tests/basis/mapping/lifecycle.rs#L130 "only_the_original_access_pair_can_change_a_protection_revision"
[H61]: ../../server/tests/basis/mapping/lifecycle.rs#L193 "rediscovery_rejects_a_new_target_even_after_an_immediate_close"
[H62]: ../../server/tests/basis/mapping/seat.rs#L10 "both_profiles_retain_private_and_published_seats_to_their_own_exit"
[H63]: ../../server/tests/basis/mapping/seat.rs#L57 "counted_seat_blocks_drain_after_the_private_reservation_rolls_back"
[H64]: ../../server/tests/basis/mapping/seat.rs#L62 "tracked_reservation_blocks_drain_after_the_published_unit_leaves"
[H65]: ../../server/tests/basis/material/mod.rs#L173 "retained_use_positions_require_the_same_original_cell_generation"
[H66]: ../../server/tests/basis/mapping/link.rs#L109 "parent_closure_covers_every_link_without_overwriting_individual_requests"
[H67]: ../../server/tests/utils/list.rs#L87 "neither_a_missing_head_nor_a_zero_count_alone_allows_reclamation"
[H70]: ../../server/tests/basis/mapping/lifecycle.rs#L161 "projection_preserves_target_presence_through_interrupted_protection"
[H71]: ../../server/tests/basis/material/mod.rs#L429 "failed_cancellation_and_withdrawal_keep_distinct_effect_slots"
[H72]: ../../server/tests/basis/mapping/memo.rs#L16 "equal_directory_keys_cannot_exchange_use_targets_or_parents"
[H73]: ../../server/tests/basis/unit/record.rs#L280 "the_same_pool_retains_ended_records_for_inspect_grants"
[H74]: ../../server/tests/basis/copy/mod.rs#L544 "closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation"
[H75]: ../../server/tests/basis/ordinary_ram/control_publication.rs#L13 "control_publication_is_unique_and_original_roots_retire_after_shut"
