#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

target=${1:-riscv64gc-unknown-none-elf}
build=$(cargo build --locked -p limen-server --target "$target" --message-format json)
artifact=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "limen_server")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
metal=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "metal")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
treaty=$(jq -er 'select(.reason == "compiler-artifact" and .target.name == "limen_treaty")
    | .filenames[] | select(endswith(".rmeta"))' <<<"$build")
mapfile -t dependencies < <(jq -r '
    select(.reason == "compiler-artifact") | .filenames[] | select(endswith(".rmeta"))
    | "-Ldependency=" + sub("/[^/]+$"; "")' <<<"$build" | sort -u)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

# Only the common value crates and the owner's local helpers are visible.
# Each compilation omits the other two coordinate modules entirely.
for coordinate in cell flat nest; do
    fixture=(rustc --edition 2024 --crate-type lib --emit metadata --error-format json --target "$target" \
        -D warnings -C panic=abort --cfg "coordinate=\"$coordinate\"" \
        --extern "metal=$metal" --extern "limen_treaty=$treaty" \
        "${dependencies[@]}" --out-dir "$scratch" server/tests/basis/coordinates.rs)
    "${fixture[@]}"
    case "$coordinate" in
        cell) expected='["E0624"]' ;;
        # No table accessor, no direct table or tree access, no private constructors.
        flat) expected='["E0599", "E0616", "E0616", "E0624", "E0624"]' ;;
        nest) expected='["E0603", "E0624"]' ;;
    esac
    if "${fixture[@]}" --cfg outside 2>"$scratch/coordinate.jsonl"; then
        printf 'Unexpected access to private %s construction or storage\n' "$coordinate" >&2
        exit 1
    fi
    if ! jq -es --argjson expected "$expected" '
        [.[] | select(.level == "error" and .code != null) | .code.code]
        | sort == $expected' "$scratch/coordinate.jsonl" >/dev/null; then
        cat "$scratch/coordinate.jsonl" >&2
        exit 1
    fi
done

compile=(rustc --edition 2024 --crate-type lib --emit metadata --error-format json
    --target "$target" -D warnings -C panic=abort --extern "limen_server=$artifact" --extern "metal=$metal"
    "${dependencies[@]}" --out-dir "$scratch")
# A capacity check and a checked private request borrow their exact
# positions until transfer. Reject a second writer, a repeated transfer
# or a handoff using another owner's operations.
effects=("${compile[@]}" server/tests/custody/effect.rs)
"${effects[@]}"
for probe in alias:E0499 replay:E0382 wrong_path:E0599; do
    if "${effects[@]}" --cfg "${probe%:*}" 2>"$scratch/effect.jsonl"; then
        printf 'Unexpected native effect access for %s\n' "$probe" >&2
        exit 1
    fi
    if ! jq -es --arg code "${probe#*:}" '
        [.[] | select(.level == "error" and .code != null) | .code.code]
        | length == 3 and all(. == $code)' "$scratch/effect.jsonl" >/dev/null; then
        cat "$scratch/effect.jsonl" >&2
        exit 1
    fi
done

compile+=(server/tests/entry/boot/contracts.rs)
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
# Each group exercises several independent substitutions. Every expression
# must be refused for its intended reason, even if the other ones still fail.
for group in management:E0308:5 unsealed:E0624:5 issuer-move:E0382:2 \
    evidence-authority:E0624:2 evidence-terms:E0308:3 \
    receipt-kinds:E0308:4 receipt-fields:E0616:2 receipt-access:E0624:4 \
    care-cancel:E0061:1 care-roles:E0308:2 map-commit:E0624:4 \
    native-boundary:E0603:4 device-fields:E0616:2 device-move:E0382:2 device-publish:E0133:1 \
    position-roles:E0308:5 position-keys:E0616:2 position-issuers:E0624:5 \
    nest-authority:E0308:3 entries:E0308:12 entry-keys:E0624:4 view-observation:E0616:3 \
    grip-fields:E0616:2 grip-hint:E0624:1 grip-identity:E0308:2 \
    discovery:E0308:3 cursor:E0624:2 ticket:E0308:2 action:E0599:2 request:E0616:4 issuer:E0624:5 wrong-storage:E0308:13 \
    fields:E0616:7 table:E0624:2 grant:E0599:3 returned:E0308:2 republish:E0599:1 notice:E0616:3 \
    cage-custody:E0308:6 cage-custody-move:E0382:3 \
    cage-authority:E0308:3 cage-key:E0624:1 cage-roles:E0308:4 copy-ids:E0308:2 copy-fields:E0616:3 copy-terms:E0616:4 group-roles:E0308:4 \
    room-roles:E0308:2 fault-roles:E0308:4 fault-move:E0382:2 native-source:E0616:2 \
    native-issuer:E0624:3 native-position:E0308:2 \
    peer-fields:E0616:4 peer-reuse:E0499:1 peer-length:E0308:1; do
    IFS=: read -r contract expected count <<<"$group"
    if "${compile[@]}" --cfg "contract=\"basis-$contract\"" 2>"$scratch/errors.jsonl"; then
        printf 'Basis contract %s unexpectedly compiled\n' "$contract" >&2
        exit 1
    fi
    if ! jq -es --arg code "$expected" --argjson count "$count" '
        [.[] | select(.level == "error" and .code != null) | .code.code]
        | length == $count and all(. == $code)' "$scratch/errors.jsonl" >/dev/null; then
        cat "$scratch/errors.jsonl" >&2
        exit 1
    fi
done
printf 'Boot compiler contracts passed on %s\n' "$target"
