# Metal public interface audit

The source snapshot is merged Limen
[`8576b512`](https://github.com/shuyra-arche/limen/tree/8576b512222f54c6ca37c1b21f3bd69a78d75430),
tree `8bf95706297931ba49ff9becaffa6ba1a48124b0`, with
`nightly-2026-11-25`. This is an evidence snapshot for
[#661](https://github.com/shuyra-arche/limen/issues/661), not another design or
implementation tracker. The governing responsibility and binding contracts
remain in [Document Limen](https://github.com/shuyra-arche/document-limen/blob/dae298c5c5341dd5ce1552cb6337b5a78e382612/metal/interfaces.md).

## Coverage

The four recorded compiler views cover the normal `metal` package without
the optional `native-fixtures` feature: x86_64 Linux Host, RV64 none-elf,
AArch64 UEFI and x86_64 UEFI. The union contains **4,722 local
definition/member/implementation records** and **380 re-export edges**.
The extractor reports zero unresolved rustdoc IDs in those views. This is
broader than listing modules and enum variants; it includes fields, inherent
methods, trait items, local implementations, derived relationships, aliases
and local types reachable through public signatures.

| Source domain | Canonical records | Evidence and owner review |
| --- | ---: | --- |
| Processor | 1,607 | [Processor, Chrono and Interrupt](processor-chrono-interrupt.md) |
| Chrono | 93 | Same report |
| Interrupt | 458 | Same report |
| Memory | 1,508 | [Memory, Description, Firmware and Boot](memory-domains.md) |
| Description | 377 | Same report |
| Firmware | 268 | Same report |
| Boot | 35 | Same report |
| Model | 155 | [Model, Module and PCI](core.md) |
| Module | 191 | Same report |
| PCI | 29 | Same report |
| Crate root | 1 | `metal`, defined by `metal/src/lib.rs`; the common library namespace owns no runtime instance. Its children are the domains above. |

The domain indexes partition the canonical source definitions. Re-exports
can cross domains, and generic aliases can name the same definition. A row's
target set describes that definition's presence; it does not imply that every
alias in the row is available on every target. Re-export metadata preserves
its actual target set. Original input hashes and per-target counters are
retained with the domain metadata. Raw compiler JSON is working data and is
not committed.

## Reading the evidence

Each family names its actual definition owner, consumer/provider/assembly
roles and reviewed source witnesses. Provider is a role: Server's CellPage,
for example, supplies the TableMaterial contract without becoming an
architecture backend. Similarly, an ISA-specific type can be a required
consumer contract. Module names alone do not settle visibility.

The reference scanner records qualified paths, scoped imports/re-exports and
trait implementations. These are source dependencies, not execution traces.
It does not infer the target of an arbitrary `.read`, `.new`, `.clock` or
field access. Selected receiver calls have separately reviewed typed
witnesses; other such members remain explicitly unresolved. Empty evidence
does not prove absence of repository or downstream consumers and never
authorizes deletion.

Later typed-source findings are recorded separately in the domain reports,
including the [device-barrier witness](memory-domains.md#additional-device-barrier-witness),
[Cache publication witnesses](memory-domains.md#additional-cache-publication-witnesses),
[requester-command witnesses](memory-domains.md#additional-requester-command-witnesses)
and [Chrono and Interrupt witnesses](processor-chrono-interrupt.md#additional-chrono-and-interrupt-witnesses).
They do not rewrite the generated classifications, witness totals or pinned
source revision. A retained `U` continues to describe the recorded reference
pass and its registered witness set.

This completes the recorded configuration's definition enumeration and
family ownership review. It does not claim a compiler-resolved call graph,
every possible feature combination or completion of every #661 acceptance
condition. A subsequent visibility change must close the actual caller,
construction, recovery and test/bench set for that change.

## Sstc change after this snapshot

The accompanying implementation follows
[design #213](https://github.com/shuyra-arche/document-limen/pull/213).
Its deliberate public delta is separate from the historical counts above:

- `SupervisorRegisters` loses the two comparator methods, and
  `SupervisorOperations` loses their two fields. Reception-line providers no
  longer implement an optional Sstc capability.
- `reception::timer::SstcRegisters` owns those two native operations.
  `Timer::admit_sstc<R>` fixes the chosen provider in the original Timer.
- The backend exports its native Sstc implementation and Platform/guest
  supplies the corresponding type. Existing admission sites explicitly
  select it; SBI construction needs no Sstc provider.

The runtime Timer retains the same Counter/Reception loans, state transitions
and pending responsibilities. An immutable private table preserves the
selected operations through readback, coverage and recovery. This is a Rust
source/layout migration and requires rebuilding matched Images. The new
native fixture checks independent selection; it does not turn this index
into real-board or timing evidence.

On RV64 with the recorded nightly, a standalone no_std probe of the built
metadata measured `Timer` at 72 bytes with alignment 8, unchanged from the
snapshot. The real `admit_sstc::<Sstc>` instantiation emitted a private
two-pointer table of 16 bytes with alignment 8. `SupervisorOperations` now
measures 48 bytes with alignment 8. An Sstc read crosses one provider function
pointer; a write and its immediate readback cross two. The table and dispatch
code have costs even though the Timer's object size is unchanged. Final-link
table deduplication, whole-image code size and hardware latency were not
measured. These layouts are compiler observations, not a stable Module ABI.

## Reproduction

Use a checkout at the source snapshot above and the recorded toolchain. Keep
production target flags and warnings enabled. Generate rustdoc JSON for each
of the four target triples with:

```sh
cargo rustdoc --locked -p metal --lib --target TARGET -- \
  -Z unstable-options --output-format json --document-hidden-items
```

Copy each generated `metal.json` into the same input directory, naming each
file `<target-triple>.json`. The exact Cargo output path is reported by the
command. Keep this audited source checkout separate from the current tool
checkout. Build the independent [Rust audit tool](../../tools/metal-audit/README.md)
from the current checkout, then pass the audited checkout as `SOURCE_ROOT`:

```sh
cargo build --locked --manifest-path tools/metal-audit/Cargo.toml --target-dir /tmp/metal-audit-target
/tmp/metal-audit-target/debug/metal-interface-audit extract /path/to/inputs /tmp/metal-inventory.json
/tmp/metal-audit-target/debug/metal-interface-audit references /tmp/metal-inventory.json SOURCE_ROOT /tmp/metal-references.json
/tmp/metal-audit-target/debug/metal-interface-audit report /tmp/metal-inventory.json /tmp/metal-references.json SOURCE_ROOT /tmp/metal-report
```

The tool runs locally without altering production code or performing network
requests. It regenerates the TSV indexes and JSON manifests; the Markdown
reports are the accompanying human-reviewed owner analysis. The report stage
requires the clean source revision recorded by its ownership rules. Updating
that revision requires reviewing the changed declarations and typed witnesses
before replacing the recorded report. Extraction and reference scanning can
be run separately to gather evidence for that review.
