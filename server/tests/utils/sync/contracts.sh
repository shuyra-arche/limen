#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

target=${1:-riscv64gc-unknown-none-elf}
packages=(-p limen-server)
if [[ $target == x86_64-unknown-uefi ]]; then packages+=(-p metal-x86-64); fi
build=$(cargo build --locked "${packages[@]}" --target "$target" --message-format json)
artifact=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "limen_server")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
metal=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "metal")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
mapfile -t dependencies < <(jq -r '
    select(.reason == "compiler-artifact") | .filenames[] | select(endswith(".rmeta"))
    | "-Ldependency=" + sub("/[^/]+$"; "")' <<<"$build" | sort -u)
if [[ $target == x86_64-unknown-uefi ]]; then
    apic=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "metal_x86_64")
        | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
    dependencies+=(--extern "metal_x86_64=$apic")
fi
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

compile=(rustc --edition 2024 --crate-type lib --emit metadata --error-format json
    --target "$target" -D warnings -C panic=abort --extern "limen_server=$artifact" --extern "metal=$metal"
    "${dependencies[@]}" --out-dir "$scratch" server/tests/utils/sync/contracts.rs)
"${compile[@]}"

reject() {
    local contract=$1 code=$2 emit=${3:-metadata}
    if "${compile[@]}" --emit "$emit" --cfg "contract=\"$contract\"" 2>"$scratch/errors.jsonl"; then
        printf 'Sync contract %s unexpectedly compiled\n' "$contract" >&2
        return 1
    fi
    if ! jq -es --arg code "$code" 'any(.[]; .level == "error" and .code.code == $code)' \
        "$scratch/errors.jsonl" >/dev/null; then
        cat "$scratch/errors.jsonl" >&2
        return 1
    fi
}

reject escape E0521
reject escape-single E0521
reject alias E0499
reject forget E0507
reject send E0277
reject sync E0277
reject masking-scope E0433
reject entry-scope E0603
reject local-scope E0603
reject interrupt-send E0277
reject interrupt-sync E0277
reject interrupt-copy E0277
reject interrupt-forge E0624
reject interrupt-escape E0521
reject fault-send E0277
reject fault-sync E0277
reject fault-copy E0277
reject fault-escape E0521
reject fault-frame-scope E0616
reject fault-return-scope E0616
reject register-scope E0603
reject clock-bind-scope E0133
reject clock-send E0277
reject clock-sync E0277
reject clock-sample-unchecked E0133
reject clock-deadline-escape E0515
reject native-frame-scope E0616
reject firmware-service-forge E0603
reject sample-forge E0624
reject deadline-issue-scope E0624
reject deadline-count-scope E0616
reject timer-receipt-send E0277
reject timer-receipt-sync E0277
reject timer-receipt-copy E0277
reject timer-receipt-forge E0451
reject timer-receipt-escape E0521
reject timer-receipt-issue-scope E0133
reject timer-receipt-reissue E0382
reject timer-receipt-borrow-scope E0515
reject timer-receipt-borrow-mut-scope E0624
reject stop-without-receipt E0308
reject stop-source-unqualified E0277
# The inline diagnostic budget is checked when the generic constructor is
# instantiated for code generation, not by metadata-only type checking.
reject stop-failure-size E0080 obj
reject stop-failure-alignment E0080 obj
reject stop-failure-thread-safety E0277
reject stop-failure-lifetime E0521
if [[ $target == x86_64-unknown-uefi ]]; then
    reject relative-reminder-stop E0277
fi
printf 'Sync compiler contracts passed on %s\n' "$target"
