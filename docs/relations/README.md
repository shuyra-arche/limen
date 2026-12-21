# Server relationship review

A delayed caller must see the original decision, return the original material
or fail without changing its replacement. This review asks what information
and authority each operation actually needs to meet that rule.

| Start here | What to check |
| --- | --- |
| [Server boundaries](server.md) | Removal checks by owner, two interrupted operations and a reproducible inventory |
| [Who can retire a use](settlement.md) | Trace an accepted Copy, replay, handoff and final return |
| [Memory ownership](memory.md) | Local checks, handoff boundaries and retained obligations |
| [Flat declarations](flat.md) | 157 decisions on holdings, care, conversion, content and DELETE |
| [Nest declarations](nest.md) | 162 decisions on addresses, projection, execution, recovery and delivery |
| [Operations across owners](operations.md) | 68 groups from issuance through native return, with code and checks |
| [Test index](witnesses.md) | 76 host tests and 18 RV64 guest routines used by the declaration tables |
| [Rust migration](migration.md) | Source changes, checked construction and observable differences |
| [Costs and verification](verification.md) | Target layouts, execution evidence and limits |

## How to decide

First name the issuing owner, the protected facts it can read and the point
at which an operation can no longer roll back. Include failure, retry, closure,
replay and the last usable generation. A successful path alone is insufficient.

1. **Recoverable facts.** Give the expression over ordinary relationships
   that reconstructs the fact. Check each operation that can change one of
   its inputs. A position can omit its parent only while an exact parent is
   retained and supplied again before crossing that boundary.
2. **Independent facts.** Find two legal histories that look identical after
   erasing the fact but require different answers. Preserve the smallest
   distinction that separates them. A borrowed plan can cease to exist after
   one Turn. A pending effect or returned receipt may have to survive many.
3. **Authority and material.** Ask who may construct, transfer and consume
   each value. A private zero-sized witness can prevent a forbidden call.
   Equal bit patterns cannot justify interchanging roles or duplicating a
   return obligation. Use an alias when the ordinary type already enforces
   the required distinction.
4. **Joint commit.** Inventory actual locks, limits, shared pools, per-index
   order and destination capacity before the first write. Recheck discovery
   under the final protection. On rejection leave the original input available.
   After acceptance keep a path to the original owner even if the caller exits.

## Three decisions to inspect

### Finding the next Flat holding

Closing issuance prevents insertion and replacement. During DELETE the set of
ranges can only shrink. The next candidate is therefore the least remaining
range, if one exists. A different owner may release a range while the first
return is blocked. Recompute the minimum and match its exact key and receiver
under protection before returning it. This removes the page cursor. An empty
range set still cannot prove that a previously returned Cell has been refunded.

### Recovering a Memo parent

Spans cannot overlap one another. A Memo is either independent or fully
contained in one Span. Admission forbids inserting a Span across an independent
mapping and removal cannot release the parent while a child remains.
Consequently the Span containing a live Memo's start, when present, is its
unique parent. A receipt must record the original placement before removal.
Looking up that same address after reuse could instead find another parent.

### Keeping a second View access

Start with a live revision and interrupt an edit by removal. No edit and a
pending narrowing can both hold exactly one access. Only the narrowing owes
a decision for the successor revision. A widening also holds a second access
until publication or withdrawal. The outer stage distinguishes no edit from
an edit. Inside the edit an optional new access distinguishes narrowing from
widening. Derive the successor only after checking that it exists. The revision
seen by a waiting observer can predate both and remains in the receipt.

## Scope and counts

The comparison starts at [migration after #703](https://github.com/shuyra-arche/limen/tree/6ac762a37f20b9bce66c1873b52665f3a1566271).
The counts and costs below describe the [reviewed revision](https://github.com/shuyra-arche/limen/tree/0b4438b092db0643aa754fa46833f183c6f92177).
The [Rust migration](migration.md#coordinate-and-owner-paths) covers the
subsequent changes to Grip, the coordinate modules and operation owners.
[Current verification](verification.md#coordinate-and-owner-checks) and
[earlier Grip results](verification.md#cell-access-checks) are separate. Relative source links follow the current tree.

The reviewed Server source tree is `cf367a29f25c2044881e87adec7ba731c1c79be4`.
The test tree is `7e6f02a23f641c043686d37d1cbf1a0cb75b367e`. Compare these
with `git rev-parse HEAD:server/src HEAD:server/tests` at the reviewed revision.

| Owner | Structs and enums | Type aliases | Traits | Names removed | Converted to aliases |
| --- | ---: | ---: | ---: | ---: | ---: |
| Flat | 119 → 76 | 18 → 56 | 0 → 0 | 25 | 29 |
| Nest | 143 → 81 | 6 → 33 | 3 → 2 | 46 | 25 |

The rows are the union of declarations from both revisions. Count source
items under `server/src/basis/flat` and `server/src/basis/nest` before macro
expansion, including private items. Match module path and name, treating
`mod.rs` as its directory. Follow six moves explicitly. Flat's `State` moved
to storage. `DeckClose`, `DeckPublication`, `IssueSeal` and `FoundingSeal`
moved from Deck authority to construction. `FaultNotice` moved from delivery
to fault handling. Re-exports do not create a second declaration.

**Removed** covers 41 structs, 24 enums, four aliases and two traits.
**Merged** means a concrete declaration became an alias. **Alias** also covers new names for existing
mechanisms. Each other row describes a shared implementation or the reason
for keeping a distinction. An observation can contain returned data without
granting access. A checked input can restrict who may perform a step without
owning persistent state.

The arguments depend on the stated invariants. The linked tests exercise
specific witnesses and rejection paths. They cannot establish equivalence for
all possible schedules, hardware or future changes to those invariants.
