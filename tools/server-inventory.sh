#!/usr/bin/env bash
# Source declarations and their presence in public Rust documentation.
# Usage: bash tools/server-inventory.sh [target-triple] > inventory.tsv
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
target=${1:-riscv64gc-unknown-none-elf}
build=$(cargo metadata --locked --format-version 1 --no-deps | jq -er .target_directory)
rows() {
    cargo rustdoc --locked -p limen-server --lib --target "$target" -- \
        -Z unstable-options --output-format json "$@"
    jq -er -f tools/server-inventory.jq "$build/$target/doc/limen_server.json"
}
# A pub declaration inside a private module can have a public re-export.
# Match the actual second compilation, without relying on rustdoc IDs.
printf 'file\tline\tcolumn\tkind\tparent\tname\tvisibility\tdocumented\n'
{
    rows | sed 's/^/public\t/'
    rows --document-private-items | sed 's/^/all\t/'
} | awk -F '\t' '
    $1 == "public" { seen[substr($0, 8)] = 1; next }
    { row = substr($0, 5); print row "\t" (row in seen ? "yes" : "no") }
' | LC_ALL=C sort -k1,1 -k2,2n -k3,3n
