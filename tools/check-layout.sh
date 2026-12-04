#!/usr/bin/env bash
# Check the Git index, including nested standalone guests and staged additions.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
declare -A sources=() directories=()
while IFS= read -r -d '' path; do
    [[ $path != *.rs ]] || sources[${path%.rs}]=1
    parent=$path
    while [[ $parent == */* ]]; do
        parent=${parent%/*}
        directories[$parent]=1
    done
done < <(git ls-files --cached --deduplicate -z)
status=0
for stem in "${!sources[@]}"; do
    if [[ ${directories[$stem]+present} ]]; then
        printf 'Rust file/directory conflict: %q + %q\n' "$stem.rs" "$stem/" >&2
        status=1
    fi
done

if git grep --cached -nE \
    'crate::(basis|cross|entry)::|^[[:space:]]*(basis|cross)([[:space:]]*[,}]|::)|^[[:space:]]*use[[:space:]].*(basis|cross)::' \
    -- 'server/src/metal/*.rs'; then
    printf '%s\n' 'Metal must not depend on Basis, Cross or Entry.' >&2
    status=1
fi
if git grep --cached -nE \
    'crate::(cross|entry)::|^[[:space:]]*(cross|entry)([[:space:]]*[,}]|::)|^[[:space:]]*use[[:space:]].*(cross|entry)::' \
    -- 'server/src/basis/*.rs'; then
    printf '%s\n' 'Basis must not depend on Cross or Entry.' >&2
    status=1
fi
# Register access and ISA selection belong to Metal, including fault capture.
if git grep --cached -nE \
    '\btarget_arch[[:space:]]*=|\b(aarch64|riscv64|x86_64)[[:space:]]*::|::[[:space:]]*(aarch64|riscv64|x86_64)\b' \
    -- 'server/src/basis/*.rs' 'server/src/cross/*.rs' 'server/src/entry/hook/*.rs'; then
    printf '%s\n' 'Basis, Cross and Entry hooks must use the Metal contract for ISA-specific behavior.' >&2
    status=1
fi
if git grep --cached -nE \
    'cfg[[:space:]]*\([[:space:]]*any[[:space:]]*\([[:space:]]*(limen_target[[:space:]]*,[[:space:]]*test|test[[:space:]]*,[[:space:]]*limen_target)\b' \
    -- 'server/src/basis/*.rs' 'server/src/cross/*.rs'; then
    printf '%s\n' 'Shared Basis and Cross behavior must also compile in the ordinary Host library.' >&2
    status=1
fi
if git grep --cached -nE \
    '(::internal::|^[[:space:]]*internal::|\b(InternalFormat|LocalRoot|LocalTableError|SwitchError|CLAIM_WORDS|TABLE_ENTRIES|PAGE_BYTES|LiveEntry)\b|\bdescriptor::)' \
    -- 'server/src/metal/memory/mmu/table/*.rs' 'server/src/metal/memory/mmu/treaty/format.rs'; then
    printf '%s\n' 'The common MMU tree and structural format contract must not depend on native CPU table machinery.' >&2
    status=1
fi
if git grep --cached -nE '\b(InternalFormat|LocalRoot|LocalTranslation)\b' \
    -- 'server/src/metal/memory/mmu/treaty/mod.rs' 'server/src/basis/cell/table.rs'; then
    printf '%s\n' 'MMU Treaty and Cell table material must not export native table or translation types.' >&2
    status=1
fi
exit "$status"
