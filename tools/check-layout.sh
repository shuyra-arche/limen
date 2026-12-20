#!/usr/bin/env bash
# Check the Git index, including nested standalone guests and staged additions.
set -euo pipefail
tools=$(cd "$(dirname "$0")" && pwd)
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
operations=('server/src/care.rs' 'server/src/cross/*.rs' 'server/src/custody/*.rs' 'server/src/span.rs')
if [[ ${directories[server/src/metal]+present} || ${sources[server/src/metal]+present} ]]; then
    echo 'Server must not contain a second Metal implementation or forwarding module.' >&2
    status=1
fi
for stem in "${!sources[@]}"; do
    if [[ ${directories[$stem]+present} ]]; then
        printf 'Rust file/directory conflict: %q + %q\n' "$stem.rs" "$stem/" >&2
        status=1
    fi
done

if git grep --cached -nE \
    'limen_(server|treaty)::|crate::(basis|care|cross|custody|entry|span)::|^[[:space:]]*(basis|cross)([[:space:]]*[,}]|::)|^[[:space:]]*use[[:space:]].*(basis|cross)::' \
    -- 'metal/src/*.rs' 'metal/*/src/*.rs'; then
    printf '%s\n' 'Metal must not depend on Server or Treaty.' >&2
    status=1
fi
if git grep --cached -nE \
    'crate::(care|cross|custody|entry|span|units)::|^[[:space:]]*(cross|entry|units)([[:space:]]*[,}]|::)|^[[:space:]]*use[[:space:]].*(cross|entry|units)::' \
    -- 'server/src/basis/*.rs'; then
    printf '%s\n' 'Basis must not depend on operation entry points, Entry or Units.' >&2
    status=1
fi
if git grep --cached -nE \
    'crate::(entry|units)::|^[[:space:]]*units::|^[[:space:]]*use[[:space:]].*crate::(entry|units)::' \
    -- "${operations[@]}"; then
    printf '%s\n' 'Joint operations and native custody must not depend on Entry or service Units.' >&2
    status=1
fi
if git grep --cached -nE 'crate::(care|cross|span)::' -- 'server/src/custody/*.rs'; then
    printf '%s\n' 'Native custody cannot call execution or Cage adapters.' >&2
    status=1
fi
# Also check direct expressions outside use declarations.
if git grep --cached -nE \
    'limen_treaty::units::|\bunits::(execution|communication)::|communication::(interrupt|sign)::|\bContract::(Execution|Sign|Interrupt)\b|\bOperation::(Submit|SignWait|Interrupt|Inspect)\b' \
    -- 'server/src/entry/*.rs'; then
    printf '%s\n' 'Entry must use the generic routed capture contract.' >&2
    status=1
fi
# Read the index even when a staged import spans lines. An empty fixture
# has no matching source lines (git grep status 1).
if ! { git grep --cached -n -e '^' -- 'server/src/basis/*.rs' "${operations[@]}" 'server/src/entry/*.rs' || [[ $? == 1 ]]; } |
    awk -F: -f "$tools/check-imports.awk"; then
    status=1
fi
# The shared crate may define native contracts but cannot issue ISA
# instructions or import the provider chosen by the final image.
if git grep --cached -nE \
    '\b(asm|global_asm|naked_asm)[[:space:]]*!|\bmetal_(riscv64|aarch64|x86_64|platform)\b' \
    -- 'metal/src/*.rs'; then
    printf '%s\n' 'Native implementation belongs to the selected Metal backend.' >&2
    status=1
fi
# Register access and ISA selection belong to Metal, including fault capture.
if git grep --cached -nE \
    '\b(asm|global_asm|naked_asm)[[:space:]]*!|\bmetal_(riscv64|aarch64|x86_64|platform)\b|\btarget_arch[[:space:]]*=|\b(aarch64|riscv64|x86_64)[[:space:]]*::|::[[:space:]]*(aarch64|riscv64|x86_64)\b' \
    -- 'server/src/*.rs'; then
    printf '%s\n' 'Server must use the Metal contract for ISA-specific behavior.' >&2
    status=1
fi
if git grep --cached -nE \
    '\b(limen_image|limen_handoff|limen_firmware|target_os|target_env)\b' \
    -- 'server/src/basis/*.rs' "${operations[@]}"; then
    printf '%s\n' 'Basis, joint operations and native custody must also compile in the ordinary Host library.' >&2
    status=1
fi
if git grep --cached -nE \
    '(::internal::|^[[:space:]]*internal::|\b(InternalFormat|LocalRoot|LocalTableError|SwitchError|CLAIM_WORDS|TABLE_ENTRIES|PAGE_BYTES|LiveEntry)\b|\bdescriptor::)' \
    -- 'metal/src/memory/mmu/table/*.rs' 'metal/src/memory/mmu/treaty/format.rs'; then
    printf '%s\n' 'The common MMU tree and structural format contract must not depend on native CPU table machinery.' >&2
    status=1
fi
if git grep --cached -nE '\b(InternalFormat|LocalRoot|LocalTranslation)\b' \
    -- 'metal/src/memory/mmu/treaty/mod.rs' 'server/src/basis/material/table/*.rs'; then
    printf '%s\n' 'MMU Treaty and Cell table material must not export native table or translation types.' >&2
    status=1
fi
exit "$status"
