# Who can retire a use

[Memory ownership](memory.md) · [Copy admission and recovery](../memory-maintenance.md#zero-copy-and-recovery) · [Operation index](operations.md)

A revocation scan can find an outstanding use after its submitter has
gone. Discovery gives the scan a copyable branch and ordinal. The original
consumer still owns the registration and decides when its effect has ended.

## Follow one Copy

1. The two Cells keep their mappings during preparation. Admission checks
   the ordered source and destination, including their combined demand on
   shared storage. On refusal both requests stay available for cancellation
   or retry. Zero needs only the write side.
2. After admission the receiver holds each mapping together with its
   physical use. Under the position Turn, [take_bytes](../../server/src/basis/care/receiver/effect.rs#L18)
   checks the original IDs and selects one executor. The executor works
   outside the Turn. Neither revocation nor the loss of the submitter can
   cancel an accepted write.
3. The last byte access precedes a Release store. A retry after that store
   skips the byte operation. A retry before it sees an executing operation
   as busy, even if the last byte has already changed. The receiver needs
   this independent completion word because it retains the same mappings
   on both sides of publication. There is no separate EffectClaim.
4. After observing completion with Acquire, [finish_all](../../server/src/basis/material/general/care/usage.rs#L400)
   checks both original rounds, receivers, targets and edge pools before
   taking either mapping. A missing pool leaves both sides in place.
   Under the same Turn the receiver returns each mapping and consumes
   the corresponding [RegisteredUse](../../server/src/basis/pend/branch/revocation.rs#L91).
   The saved outcome can outlive both Cells.

## Other consumers

| Owner | Before surrender | What remains |
| --- | --- | --- |
| [CPU byte request](../../server/src/basis/material/general/direct/mod.rs#L235) | Recover the exclusive byte and recheck the right to execute under the same Turn | A cancelled request returns its uses without performing the byte operation |
| [View withdrawal](../../server/src/basis/mapping/view/retirement.rs#L193) | Validate all retained grants, the original physical access and any pending replacement before unlinking | The last View alone can settle its Memo |
| [Protection](../../server/src/basis/mapping/view/revision.rs#L307) | Validate the original pair and target rights for widening | Widening installs the new access and its audience together. Narrowing keeps the original pair |
| [Direct consumer](../../server/src/basis/material/general/direct/access.rs#L82) | Drain and stop the original source before returning both uses | Only the issuer can report command success. Drain leaves a lost acknowledgement uncertain. |
| Recovery request | Check the attempt, the original grant and applicable reader constraints | The publication decision survives grant surrender until acknowledgement |

A [physical access](../../server/src/basis/material/grip/access.rs#L410)
consumes one Grip and its own registration together. Each consumer checks
its own effect boundary. A copied locator can still plan, check and discover
a use, but can no longer unregister one. A dropped owner does not settle
an edge. The durable consumer must keep it until the joint commit.

## Regression checks

- [Both sides before and after the byte copy](../../server/tests/basis/care/copy.rs#L5)
- [A revoked submitter and a missing edge pool](../../server/tests/basis/pend/branch.rs#L1498)
- [An incomplete two-pool plan and retry](../../server/tests/basis/pend/branch.rs#L1574)
- [Two separate physical uses through handoff](../../server/tests/basis/material/mod.rs#L949)
- [Original byte and current rights after revocation](../../server/tests/basis/material/mod.rs#L1064)
- [Both exclusive registrations through control closure](../../server/tests/basis/material/mod.rs#L1146)

The public Rust signatures, prepaid entry counts and wire formats are
unchanged. Rebuild images embedding the [smaller direct consumers](verification.md#physical-access-storage). The receiver still
owns the ordered requests and their result. This change does not replace
the recovery policy, fault delivery or scheduling contracts.
