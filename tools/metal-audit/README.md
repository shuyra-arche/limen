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

## Compiler-resolved expression witnesses

The optional [typed collector](typed.rs) uses the pinned nightly's
`rustc-dev`. It is a separate Cargo workspace wrapper. It adds no compiler
dependency to the ordinary inventory tool or the Kernel. Run from the Limen
root with a fresh target directory so cached crates cannot hide observations.

```sh
rustup component add rustc-dev
audit=$(mktemp -d)
sysroot=$(rustc --print sysroot)
rustc --edition=2024 -Dwarnings -L "$sysroot/lib" tools/metal-audit/typed.rs -o "$audit/collect"
(
  set -eu
  export LD_LIBRARY_PATH="$sysroot/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  export RUSTC_WORKSPACE_WRAPPER="$audit/collect"
  export CARGO_TARGET_DIR="$audit/build" CARGO_INCREMENTAL=0
  for target in x86_64-unknown-linux-gnu riscv64gc-unknown-none-elf aarch64-unknown-uefi x86_64-unknown-uefi
  do
    export METAL_CALLS="$audit/$target"
    mkdir "$METAL_CALLS"
    case "$target" in
      *linux*) cargo check --locked --workspace --all-targets --target "$target" ;;
      *)
        arch=${target%%-*}
        if [ "$arch" = riscv64gc ]; then arch=riscv64; fi
        cargo check --locked -p limen-server -p metal-platform --target "$target"
        cargo -Z panic-abort-tests check --locked --manifest-path verify/Cargo.toml \
          -p kernel-guest -p "$arch-guest" --tests --benches --target "$target"
        ;;
    esac
    LC_ALL=C sort -u "$METAL_CALLS"/*.tsv > "$audit/$target.tsv"
  done
)
```

Use results only after the relevant Cargo command succeeds. The per-process
filenames carry no semantic identity. Each row contains the caller Package,
crate, expression kind, compiler path, Metal definition span, use span and
outer expansion call site. Cargo paths may be relative to either workspace.
For example, inspect `grep -F 'peer::Peer::' "$audit"/*.tsv` and check the
definition span in the same source revision. Public aliases can lead to
different printed paths for one definition. The collector also sees private
uses inside Metal. Match the definition and target to the corresponding
rustdoc view before counting public callers.

Method calls use the compiler's selected item. A generic or dynamic call can
resolve to a trait item while the concrete provider remains unknown. The
collector also records expression paths, named struct/union field accesses
and initializers. It does not enumerate type syntax, pattern destructuring,
all macro inputs or downstream builds. A missing row leaves use unresolved.
The original syntax scan and frozen report retain their own coverage rules.
