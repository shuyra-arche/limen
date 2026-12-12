#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

target=${1:-riscv64gc-unknown-none-elf}
build=$(cargo build --locked -p limen-server --target "$target" --message-format json)
artifact=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "limen_server")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
metal=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "metal")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
mapfile -t dependencies < <(jq -r '
    select(.reason == "compiler-artifact") | .filenames[] | select(endswith(".rmeta"))
    | "-Ldependency=" + sub("/[^/]+$"; "")' <<<"$build" | sort -u)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

compile=(rustc --edition 2024 --crate-type lib --emit metadata --error-format json
    --target "$target" -D warnings -C panic=abort --extern "limen_server=$artifact" --extern "metal=$metal"
    "${dependencies[@]}" --out-dir "$scratch" server/tests/entry/boot/contracts.rs)
"${compile[@]}"
for contract in receiver role mapping material grant mapping-move material-move \
    return-authority return-clone return-construction pend-pool-lifetime pend-edge-lifetime pend-pool-permit pend-scope-lifetime \
    pend-pool-thread cage-close-owner cage-close-receipt current-construction room-construction \
    dispatcher-construction local-qualification table-material-publication table-preparation-move table-private-material table-native-descriptor \
    table-format-alias table-native-switch cell-root-alias flat-holding-plan history-cursor-construction; do
    expected=E0616
    case "$contract" in
        *-move) expected=E0382 ;;
        grant) expected=E0624 ;;
        table-private-material) expected=E0133 ;;
        local-qualification|table-material-publication) expected=E0451 ;;
        table-native-descriptor|flat-holding-plan) expected=E0603 ;;
        table-format-alias|cell-root-alias) expected=E0432 ;;
        return-authority|cage-close-*|table-native-switch) expected=E0599 ;;
        return-clone|pend-pool-thread) expected=E0277 ;;
        *-construction) expected=E0451 ;;
        pend-pool-lifetime|pend-edge-lifetime|pend-scope-lifetime) expected=E0521 ;;
        pend-pool-permit) expected=E0308 ;;
    esac
    if "${compile[@]}" --cfg "contract=\"$contract\"" 2>"$scratch/errors.jsonl"; then
        printf 'Boot contract %s unexpectedly compiled\n' "$contract" >&2
        exit 1
    fi
    if ! jq -es --arg expected "$expected" 'any(.[]; .level == "error" and .code.code == $expected)' "$scratch/errors.jsonl" >/dev/null; then
        cat "$scratch/errors.jsonl" >&2
        exit 1
    fi
done
printf 'Boot compiler contracts passed on %s\n' "$target"
