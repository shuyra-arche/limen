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
