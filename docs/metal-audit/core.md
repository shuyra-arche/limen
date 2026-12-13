# Model, Module and PCI interface ownership

This audit uses the merged Limen baseline
[`8576b512`](https://github.com/shuyra-arche/limen/tree/8576b512222f54c6ca37c1b21f3bd69a78d75430).
It covers the four compiler views named in the shared extraction manifest.
[The index](core.tsv) lists each local definition/member once, with its public
aliases, target presence and conservative source references. It contains 155
Model, 191 Module and 29 PCI entries. These include local impls and members;
they are not counts of independent user-facing capabilities.
The [manifest](core.json) retains the input hashes, per-target counters and
30 reexport edges with their individual target sets. An alias's target set
must be read from that edge rather than inferred from the union of all targets
on the canonical definition's TSV row.

## Owners and real consumers

| Family | Interface role and owner | Verified source use | Boundary to retain |
| --- | --- | --- | --- |
| Model coordinates, ranges and geometry | Shared checked values; the caller retains the actual space/source and authority | [Server Nest conversion](../../server/src/basis/nest/mod.rs), [allocator input](../../server/src/utils/allocator/treaty/region.rs), [RV64 format](../../metal/riscv64/standard/src/mmu/format.rs), [PCI Image](../../verify/image/guest/pci/aperture.rs) | Physical/Internal/External/relative coordinate kinds do not create address-space identity, access rights or completion evidence. Aliases such as MMU Preparation share this definition; an alias is not a second owner. |
| Module description and placement | Consumer/assembly preparation over the original image bytes; the mapping owner supplies storage and permissions | [Host module lifecycle](../../server/tests/metal/module/lifecycle.rs), [native retention](../../server/tests/metal/module/retention/mod.rs) | Parsing or placement is not publication, instruction visibility or admission to a versioned interface. |
| ModuleSlots, Module, ModuleUse and Retirement | Module owns original backing and retained dependency uses; each consumer holds its exact ModuleUse; the mapping owner settles physical effects | [RV64 encoder binding](../../metal/riscv64/standard/src/mmu/encoder/binding.rs), [native lifecycle Image](../../verify/image/module/tests/lifecycle.rs), [retention/retirement checks](../../server/tests/metal/module/retention/mod.rs) | Shut closes new uses; retirement preserves outstanding uses; reclaim returns original backing only after actual settlement. A dropped retirement attempt is not completion. |
| Contract and Interface | Exact name/ABI/version values owned by the defining consumer contract | [RV64 geometry dependency checks](../../metal/riscv64/standard/src/mmu/encoder/mod.rs), [Host version rejection](../../server/tests/metal/module/lifecycle.rs) | A matching Rust representation or numeric entry does not replace the exact retained interface use. |
| EcamBusMaster | Consumer mechanism holding the original PCI function configuration window and ordering operation | [Server PCI source owner](../../server/src/cross/usage.rs), [RV64 fixed group](../../metal/riscv64/standard/src/mmu/iommu/fixed/group.rs), [Image ECAM admission](../../verify/image/guest/pci/ecam.rs) | Clearing Bus Master Enable is not proof that previously issued DMA, translation or interconnect effects have drained. |
| MemoryDecode and BarRead | MemoryDecode owns the original source and BAR window; BarRead borrows one prepaid read position | [Image aperture construction](../../verify/image/guest/pci/aperture.rs), [mechanism implementation and private tests](../../metal/src/pci/memory_decode.rs) | Withdrawal closes new claims while retaining both windows until the read and actual disable condition settle. The restricted synchronous read contract does not establish a general asynchronous device protocol. |

The referenced operation bodies were read as owner evidence. In particular,
`Module::acquire`, `retire` and `reclaim` calls in the lifecycle/retention tests
operate on the Module returned by the immediately preceding `publish`;
`Encoder` retains the returned ModuleUse. This manual relationship is stronger
than matching an arbitrary variable method name.

## What the index establishes

The shared extractor includes public methods, fields, variants, associated
items, local trait implementations, derived relationships, aliases and types
reachable through public signatures. Every index row belongs to the source
owner above. A copied trait implementation or type alias is grouped with the
underlying definition instead of being counted as an unrelated mechanism.

Source evidence distinguishes explicit paths, imports and trait
implementations. An import is a dependency reference, not execution evidence.
The scanner does not resolve arbitrary receiver methods, fields, macro
expansions, generic dispatch or downstream external crates. Empty reference
columns therefore mean **unresolved by this scan**, not unused API. The four
printed examples per row are bounded witnesses; `reference_count` is the full
external syntactic-reference count for that row.

No Model, Module or PCI export is removed by this audit. A visibility change
still requires resolving all relevant construction, dispatch, recovery and
test/bench consumers for that particular change.

## Reproduction

After generating the shared extraction and reference JSON described in this
directory, run from the repository root:

```sh
python docs/metal-audit/core.py /tmp/metal-inventory.json /tmp/metal-references.json docs/metal-audit/core.tsv
```

Use the pinned source revision and toolchain recorded with the extraction.
The intermediate JSON files are reproducible working data, not committed
compiler output.
