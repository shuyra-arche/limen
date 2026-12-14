#!/usr/bin/env bash
# Independent compiler/linker contracts. Never execute the probe artifacts.
set -euo pipefail
fixtures=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$fixtures/../../../.." && pwd)
cd "$root"
target=${1:?target required}
profile=${2:?profile required}
case "$profile" in
    debug) cargo_profile=(); opt=0 ;;
    release) cargo_profile=(--release); opt=3 ;;
    *) echo "unsupported profile: $profile" >&2; exit 2 ;;
esac
common_symbols=(LIMEN_PROCESSOR_REGISTERS LIMEN_LOCAL_TRANSLATION
    LIMEN_INSTRUCTION_PUBLICATION LIMEN_DEVICE_BARRIER)
native_flags=()
case "$target" in
    riscv64gc-unknown-none-elf)
        native_flags=(-Crelocation-model=static -Cforce-frame-pointers=yes -Ccode-model=medium)
        link_flags=(-Clink-arg=--entry=_start)
        expected=("${common_symbols[@]}" LIMEN_RISCV_EXECUTION LIMEN_SUPERVISOR_INTERRUPTS
            LIMEN_RISCV_TRANSLATION LIMEN_RISCV_STARTUP LIMEN_RISCV_TERMINAL)
        ;;
    aarch64-unknown-uefi)
        link_flags=(-Clink-arg=/entry:efi_main)
        expected=("${common_symbols[@]}" LIMEN_ARM_STARTUP LIMEN_ARM_TERMINAL
            LIMEN_ARM_EXECUTION LIMEN_ARM_TRANSLATION LIMEN_CACHE_PUBLICATION
            LIMEN_GIC_GROUP1 LIMEN_VIRTUAL_COMPARATOR)
        ;;
    x86_64-unknown-uefi)
        link_flags=(-Clink-arg=/entry:efi_main)
        expected=("${common_symbols[@]}" LIMEN_X86_STARTUP LIMEN_X86_TERMINAL
            LIMEN_X86_EXECUTION LIMEN_X86_TRANSLATION LIMEN_XAPIC_REGISTERS LIMEN_MADT_PROCESSOR)
        ;;
    *) echo "unsupported target: $target" >&2; exit 2 ;;
esac

build=$(cargo build --locked -p metal-platform --target "$target" \
    "${cargo_profile[@]}" --message-format json)
artifact() {
    jq -ser --arg name "$1" '
        [.[] | select(.reason == "compiler-artifact" and .target.name == $name)
        | .filenames[] | select(endswith(".rlib"))] | unique |
        if length == 1 then .[0] else error("expected one rlib: " + $name) end
    ' <<<"$build"
}
platform=$(artifact metal_platform)
metal=$(artifact metal)
mapfile -t dependencies < <(jq -r '
    select(.reason == "compiler-artifact") | .filenames[] |
    select(endswith(".rmeta") or endswith(".rlib")) |
    "-Ldependency=" + sub("/[^/]+$"; "")
' <<<"$build" | sort -u)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
compile=(rustc --edition 2024 --target "$target" -Dwarnings -Cpanic=abort
    "-Copt-level=$opt" -Ccodegen-units=1 "${native_flags[@]}"
    --extern "metal_platform=$platform" "${dependencies[@]}")
# Compare only the globals defined by this independent consumer, not externs.
symbols() {
    sed -nE '/^@LIMEN_[A-Z0-9_]+ = (external|extern_weak) /d; s/^@(LIMEN_[A-Z0-9_]+) = .*/\1/p' "$1" |
        LC_ALL=C sort
}
expected_symbols() {
    printf '%s\n' "$@" | LC_ALL=C sort
}
emit_bindings() {
    local probe=$1
    "${compile[@]}" --crate-name binding_probe --crate-type lib --emit=llvm-ir \
        --cfg "probe=\"$probe\"" -o "$scratch/$probe.ll" "$fixtures/bindings.rs"
    diff -u <(expected_symbols "${expected[@]}") <(symbols "$scratch/$probe.ll")
}
reject() {
    local probe=$1 emit=$2 expression=$3
    if "${compile[@]}" --crate-name binding_probe --crate-type lib --emit="$emit" \
        --cfg "probe=\"$probe\"" --error-format=json --out-dir "$scratch" \
        "$fixtures/bindings.rs" 2>"$scratch/errors.jsonl"; then
        echo "unexpectedly accepted $probe on $target" >&2
        exit 1
    fi
    if ! jq -es --arg expression "$expression" \
        'any(.[]; .level == "error" and (.message | test($expression)))' \
        "$scratch/errors.jsonl" >/dev/null; then
        cat "$scratch/errors.jsonl" >&2
        exit 1
    fi
}
emit_bindings default
reject unknown metadata 'no rules expected.*unknown'
reject duplicate metadata 'LIMEN_[A-Z_]+.*defined multiple times'
reject duplicate_modules obj 'LIMEN_[A-Z_]+.*already defined|duplicate symbol.*LIMEN_'

if [[ "$target" == riscv64gc-unknown-none-elf ]]; then
    for probe in translation interrupt both reverse; do
        emit_bindings "$probe"
    done
    reject duplicate_role metadata 'no rules expected.*translation'
    reject wrong_translation metadata 'trait bound.*\(\).*not satisfied'
    reject wrong_interrupt metadata 'trait bound.*\(\).*not satisfied'
    for probe in legacy split; do
        "${compile[@]}" --extern "metal=$metal" --crate-name major_probe \
            --crate-type lib --emit=llvm-ir --cfg "probe=\"$probe\"" \
            -o "$scratch/$probe.ll" "$fixtures/major.rs"
        diff -u <(expected_symbols "${expected[@]}" LIMEN_RISCV_MAJOR LIMEN_MAJOR_MATERIAL) \
            <(symbols "$scratch/$probe.ll")
        grep -F 'section ".bss.limen_major_stack"' "$scratch/$probe.ll" >/dev/null
    done
fi

# Positive control and negative link: use the same real consumer and remove
# only the writer binding. A random compile or linker error is not a pass.
link=("${compile[@]}" --extern "metal=$metal" --crate-name writer_probe
    --crate-type bin --emit=link "${link_flags[@]}" "$fixtures/writer.rs")
"${link[@]}" --cfg 'probe="bound"' -o "$scratch/bound"
if "${link[@]}" --cfg 'probe="missing"' -o "$scratch/missing" >"$scratch/missing.log" 2>&1; then
    echo "writer consumer linked without a provider on $target" >&2
    exit 1
fi
if ! grep -Ei 'undefined symbol:.*LIMEN_INSTRUCTION_PUBLICATION|unresolved external symbol.*LIMEN_INSTRUCTION_PUBLICATION' \
    "$scratch/missing.log"; then
    cat "$scratch/missing.log" >&2
    exit 1
fi
printf 'Platform assembly compiler/linker contracts passed on %s / %s\n' "$target" "$profile"
