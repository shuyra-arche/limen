# What must stay in Server?

[Operation and test index](operations.md) · [Settlement](settlement.md) · [Memory](memory.md)

Follow one accepted request past the last call its issuer will ever make.
For each fact ask which two histories would become indistinguishable if
it disappeared, which owner can still tell them apart, and whether that
owner can perform the next step with capacity it already holds. A policy
can move out when its absence cannot admit a new effect, lose old material
or prevent independent retirement.

This is a review of the current profiles. The table identifies reasons
to keep responsibilities at each boundary. It does not establish that
every helper, field or Rust entry point in those modules is indispensable.

## Two changes that follow from the test

**One byte.** A [closed scan](../../server/src/basis/material/grip/scan.rs#L133)
can find an accepted request while the original operation still exists.
A permanent closure never reopens. A temporary holder must pass the
[drained check](../../server/src/basis/material/general/care/mod.rs#L377)
before reopening. This is impossible while the request retains its grip.
The [handoff](../../server/src/basis/material/general/direct/mod.rs#L346)
therefore checks the exact consumer and acknowledges discovery without
erasing the operation. [Execution](../../server/src/basis/material/general/direct/mod.rs#L235)
checks both grants and both gates under the final protection. Closure
cancels the byte effect. It still returns both registrations and records
the original result. A future early reopen would invalidate this reduction.

A missing registration in a receiver can mean either a wrong receiver or
a concurrent return. [Pend](../../server/src/basis/pend/branch/revocation.rs#L251)
can distinguish the two with one branch Turn and one pin. Direct access,
the byte worker and the maintenance receiver use that same check. Each
retains its own rule for advancing a matching effect.

**Two register pages.** The [RV64 guest](../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L613)
used to store each translation behind a device drain accessible for issue
only once. A failed withdrawal left the drain waiting on a translation
that the CPU worker could no longer reach. The guest now supplies two
[CPU positions](../../server/tests/metal/memory/mmu/riscv64/internal/owned/device.rs#L112)
before exposure. The issuer returns, its grant goes away and the binding
closes. A nested Turn rejects withdrawal with a context error. Both
translations must remain present and both sources must stay pending.
Outside that Turn the CPU retries, using no new port or grant. A repeated
withdrawal sees Gone. The existing fault probes check actual loss of User
access. The source still owes independent evidence of device drain.

The controlling program in this test is trusted with the whole register
page. Its command sequence and choice of device stay in the fixture and
User image. The test supplies a resident supervisor and exclusive CPU
root. General untrusted delegation and progress after loss of that root
are outside this profile.

## Who must still be able to act?

The [operation index](operations.md) links the individual checks to their
implementations and witnesses. Flat and Nest also have declaration reviews
for [logical contents](flat.md) and [address relations](nest.md).

| Source owner | Distinction that would be lost | Limit on the responsibility |
| --- | --- | --- |
| material, Cell, grip | A free page and the same page with a surviving reader need different release decisions. Preserve the original extent, generation and exact registrations. | A physical claim cannot choose a logical owner, device command or recovery source. |
| direct | An open branch can coexist with a shut endpoint. A live physical use and a released control holding can coexist. | Control gates the whole endpoint. Pend governs individual grants. Access keeps the two original returns. The byte consumer alone interprets Read and Write. |
| hold, Flat | Two identical extents can have different owners or an outstanding refund. | Preserve placement, content history and the original return. Select content policy outside the interval index. |
| mapping, Nest, Pager | Reusing an address can change its parent, grant or native revision while an old withdrawal is pending. | Nest arbitrates address conflicts. Pager joins the selected backing to the exact reservation. The mapping alone cannot select recovery policy. |
| lane, correspondence | An adjacent interval is legal where an overlap fails. A logical page number alone does not identify a physical page. | Derive order and offsets from checked coordinates. Leave admission and effects with their owners. |
| basis/care, care, span | A second participant can close after the first one consents. Publishing just one side loses the original withdrawal or delivery. | Preserve joint qualification, original positions and unfinished work. Callers choose the operation, range and recipient. |
| pend, qualification | A stale holding can refer to a reused position. A revoked ancestor can leave a live child with accepted uses. | Qualify constructors statically. Check generations and ancestors live. Discover outstanding targets without interpreting their effects. |
| cage, cross/holding | A visible local handle and a retained but unpublished holding permit different transfers. | Reserve destination capacity before moving the holding. Retain the exact return if delivery loses its caller. |
| copy, cross/message | The sender may leave while the receiver still owns a queued delivery. | Preserve bounded ordering, consumption and return. Payload meaning belongs to the endpoints. |
| sign, cross/park | A timeout and a grant can target the same wait. A late wake can encounter a successor. | Keep the exact registration and one winning decision. A wake only prompts a recheck. |
| unit, cross/founding, admission, inspection | A released stack may coexist with a still observable end value. A ready submission can lose its authority before publication. | Qualify founding and admission together with actual supplies. Keep end observation separate from execution storage. |
| room, cross/occupancy, participation | The same CPU can run a successor while an old charge is outstanding. | Settle against the original occupancy, fund and period. Hardware supplies the clock. Caller preference cannot certify a stop. |
| cross/continuation | A stopped Unit may still owe a wait or buffer return. The same address can now denote another allocation. | Revalidate the original destination before resumption. Keep waiting and return independent of service policy. |
| custody/effect, fixed, internal | Prepared and visible leaves can share the same address. A fixed path can exist without any leaf. | Keep native evidence until removal. A register page borrows a qualified window with device attributes. An ordinary View retains a Cell use and revision. |
| custody/external | In a fixed pair, opening one member can succeed while opening the other fails. One drain cannot settle both. | Member selection is temporary. A consumed Port prevents duplicate enable. Retain the actual stop duty before the PCI write. Metal supplies the drain contract. |
| entry/boot, entry/hook | An uninstalled layout cannot support a live root. An old captured call cannot authorize a new occupancy. | Check the real machine handoff, captured origin and return. Forward routed arguments without selecting device commands. |
| units/arguments, request, delivery, dispatch, contract | A retry can carry altered inputs after the original decision. Losing a receipt must not repeat a transfer. | Preserve original capture, route and replay terms. The supported service list reflects the current Treaty profile. |
| units/communication, execution, loader | A late interrupt can outlive its route. A failed load can leave published material requiring retirement. | Keep exact unbind, stop and rollback paths. Loader sequencing and service selection remain composition choices to review separately. |
| utils/allocator, identity, index, sync | A stale key, an outstanding refund and contention all differ from an empty slot. | Preserve bounded storage, reuse rules, queue order and exclusion. None authorizes the resource operation. |

## Reproduce the inventory

Run from the checkout with the pinned nightly, the targets listed in the
root README and jq 1.6 or later. The optional report reads two rustdoc
builds per target. No report generation runs in the kernel or guest.

```sh
for target in x86_64-unknown-linux-gnu riscv64gc-unknown-none-elf aarch64-unknown-uefi x86_64-unknown-uefi
do
    bash tools/server-inventory.sh "$target" > "/tmp/$target.tsv" || exit 1
done
```

Each row names a source location, kind, enclosing item where available,
name, declared visibility and presence in ordinary public documentation.
Filter by file and parent to find a particular owner. Public uses include
aliases. Derived implementations, private imports, impl containers and
items without a local source span are excluded. Trait implementations
can appear in documentation without being independent public operations.
Fields include requests, observations and transient values. Determine
retention from the owner and handoff. Neither a field count nor a public
Rust declaration measures the User ABI.

| Target | Source files | Modules including root | Fields | Documented functions with public visibility | Documented uses |
| --- | ---: | ---: | ---: | ---: | ---: |
| Linux host | 369 | 370 | 2828 | 1038 | 604 |
| RV64 | 370 | 371 | 2831 | 1044 | 605 |
| AArch64 UEFI | 370 | 371 | 2831 | 1042 | 605 |
| x86-64 UEFI | 370 | 371 | 2831 | 1042 | 605 |

The host omits the target hook binding. Compare like targets. On RV64
Release the byte request remains 120 bytes and its pending value 96 bytes.
The byte advance frame remains 1040 bytes. The revocation caller changed
from 352 to 288 bytes with a separate 368-byte Pend check on a miss.
These are individual compiler frames. No reduction in peak stack usage
or resident bytes is claimed.
