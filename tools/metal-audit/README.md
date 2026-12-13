# Metal interface audit tool

This independent Host tool reproduces the mechanical evidence in
[the Metal interface audit](../../docs/metal-audit/README.md). It is outside the
kernel and verification workspaces and is not a build or QEMU dependency.
The tool uses the repository's pinned Rust toolchain and its own lockfile.

## Stages

- `extract INPUT_DIR OUTPUT_JSON` reads the four recorded rustdoc JSON files.
  It groups canonical definitions, members, local implementations and aliases,
  records target presence and input hashes, and follows signature-reachable
  local types. Input filenames are `<target-triple>.json`.
- `references INVENTORY_JSON SOURCE_ROOT OUTPUT_JSON` scans tracked Rust
  sources for scoped imports, qualified paths and explicit trait provision.
  It does not infer arbitrary receiver methods or field access.
- `report INVENTORY_JSON REFERENCES_JSON SOURCE_ROOT OUTPUT_DIR` regenerates
  three domain TSV indexes and JSON manifests using the reviewed rules in
  [owners.json](owners.json). It rejects another source revision or tracked
  changes to that revision. The Markdown owner reports remain manually reviewed.

Build from the current checkout; use a separate clean checkout of the audited
revision as `SOURCE_ROOT`. The audit overview records its revision, tree,
toolchain and compiler configurations. The program performs no network
requests and does not modify the audited source.

```sh
cargo build --locked --manifest-path tools/metal-audit/Cargo.toml --target-dir /tmp/metal-audit-target
/tmp/metal-audit-target/debug/metal-interface-audit extract /path/to/inputs /tmp/metal-inventory.json
/tmp/metal-audit-target/debug/metal-interface-audit references /tmp/metal-inventory.json SOURCE_ROOT /tmp/metal-references.json
/tmp/metal-audit-target/debug/metal-interface-audit report /tmp/metal-inventory.json /tmp/metal-references.json SOURCE_ROOT /tmp/metal-report
```

Inputs and complete intermediate evidence stay outside the repository. The
committed indexes retain bounded witnesses and the input hashes. Empty or
unresolved reference evidence is not an unused-API result. A later source
revision requires reviewing ownership rules and exact receiver witnesses
before its report can replace this snapshot.
