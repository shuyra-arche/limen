#!/usr/bin/env bash
# Independent compiler/linker contracts. Never execute the probe artifacts.
set -euo pipefail
fixtures=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$fixtures/../../../.." && pwd)
cd "$root"
target=${1:?target required}
profile=${2:?profile required}
case "$profile" in
    debug) cargo_profile=() ;;
    release) cargo_profile=(--release) ;;
    *) echo "unsupported profile: $profile" >&2; exit 2 ;;
esac
common_symbols=(LIMEN_PROCESSOR_REGISTERS LIMEN_LOCAL_TRANSLATION
    LIMEN_INSTRUCTION_PUBLICATION LIMEN_DEVICE_BARRIER)
case "$target" in
    riscv64gc-unknown-none-elf)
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

# Let Cargo resolve the complete metadata and code artifacts. Newer rustc
# separates the full .rmeta from the archive stub; a direct --extern rlib
# invocation does not reproduce Cargo's dependency selection.
# These are temporary consumers, never workspace members or executed Images.
cargo build --locked -p metal-platform --target "$target" "${cargo_profile[@]}"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

consumer() {
    local name=$1 fixture=$2 direct_metal=$3
    local dir="$scratch/$name"
    mkdir -p "$dir"
    cat >"$dir/Cargo.toml" <<EOF
[package]
name = "$name"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]
resolver = "3"

[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"

[dependencies]
metal-platform = { path = "$root/metal/platform" }
EOF
    if [[ "$direct_metal" == yes ]]; then
        printf 'metal = { path = "%s/metal" }\n' "$root" >>"$dir/Cargo.toml"
    fi
    # A writer bin must not implicitly compile the Major library without
    # its probe cfg, especially on the two non-SBI targets.
    if [[ "$fixture" == writer ]]; then
        cat >>"$dir/Cargo.toml" <<EOF

[[bin]]
name = "writer"
path = "$fixtures/writer.rs"
EOF
    else
        cat >>"$dir/Cargo.toml" <<EOF

[lib]
path = "$fixtures/$fixture.rs"
EOF
    fi
    cp "$root/Cargo.lock" "$dir/Cargo.lock"
    # Adjust only the scratch lock for its independent root and closure.
    cargo metadata --manifest-path "$dir/Cargo.toml" --format-version 1 \
        --filter-platform "$target" >"$dir/metadata.json"
}
consumer platform-binding-probe bindings no
if [[ "$target" == riscv64gc-unknown-none-elf ]]; then
    consumer platform-material-probe major yes
fi
consumer platform-writer-probe writer yes
binding="$scratch/platform-binding-probe/Cargo.toml"
material="$scratch/platform-material-probe/Cargo.toml"
writer_manifest="$scratch/platform-writer-probe/Cargo.toml"
cargo_args=(--locked --target "$target" --target-dir "$root/target"
    "${cargo_profile[@]}" --message-format=json)
probe_flags=(-Dwarnings -Cpanic=abort -Ccodegen-units=1
    '--check-cfg=cfg(probe,values(any()))')
# Compare only the globals defined by this independent consumer, not externs.
symbols() {
    sed -nE '/^@LIMEN_[A-Z0-9_]+ = (external|extern_weak) /d; s/^@(LIMEN_[A-Z0-9_]+) = .*/\1/p' "$1" |
        LC_ALL=C sort
}
expected_symbols() {
    printf '%s\n' "$@" | LC_ALL=C sort
}
report_diagnostics() {
    jq -r 'select(.reason == "compiler-message") | .message.rendered // .message.message' \
        "$scratch/messages.jsonl" >&2 || cat "$scratch/messages.jsonl" >&2
    cat "$scratch/stderr.log" >&2
}
invoke() {
    local manifest=$1 kind=$2 probe=$3
    shift 3
    cargo rustc --manifest-path "$manifest" "${cargo_args[@]}" "$kind" \
        -- "${probe_flags[@]}" --cfg "probe=\"$probe\"" "$@" \
        >"$scratch/messages.jsonl" 2>"$scratch/stderr.log"
}
positive() {
    printf 'accept %s on %s / %s\n' "$3" "$target" "$profile"
    if ! invoke "$@"; then
        report_diagnostics
        exit 1
    fi
}
emit_bindings() {
    local probe=$1
    positive "$binding" --lib "$probe" "--emit=llvm-ir=$scratch/$probe.ll"
    diff -u <(expected_symbols "${expected[@]}") <(symbols "$scratch/$probe.ll")
}
reject() {
    local probe=$1 emit=$2 expression=$3
    printf 'reject %s on %s / %s\n' "$probe" "$target" "$profile"
    if invoke "$binding" --lib "$probe" "--emit=$emit"; then
        echo "unexpectedly accepted $probe on $target" >&2
        exit 1
    fi
    if ! jq -es --arg expression "$expression" \
        'any(.[]; .reason == "compiler-message" and .message.level == "error"
        and (.message.message | test($expression)))' \
        "$scratch/messages.jsonl" >/dev/null; then
        report_diagnostics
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
        positive "$material" --lib "$probe" "--emit=llvm-ir=$scratch/$probe.ll"
        diff -u <(expected_symbols "${expected[@]}" LIMEN_RISCV_MAJOR LIMEN_MAJOR_MATERIAL) \
            <(symbols "$scratch/$probe.ll")
        grep -F 'section ".bss.limen_major_stack"' "$scratch/$probe.ll" >/dev/null
    done
fi

# Positive control and negative link: the same real consumer and compiler
# invocation, with only the writer selection changed. Never execute either.
writer() {
    local probe=$1
    cargo rustc --manifest-path "$writer_manifest" "${cargo_args[@]}" --bin writer \
        -- "${probe_flags[@]}" --cfg "probe=\"$probe\"" "${link_flags[@]}" \
        >"$scratch/messages.jsonl" 2>"$scratch/stderr.log"
}
printf 'accept bound writer on %s / %s\n' "$target" "$profile"
if ! writer bound; then
    report_diagnostics
    exit 1
fi
printf 'reject missing writer on %s / %s\n' "$target" "$profile"
if writer missing; then
    echo "writer consumer linked without a provider on $target" >&2
    exit 1
fi
if ! grep -Ei 'undefined symbol:.*LIMEN_INSTRUCTION_PUBLICATION|unresolved external symbol.*LIMEN_INSTRUCTION_PUBLICATION' \
    "$scratch/messages.jsonl" "$scratch/stderr.log" >/dev/null; then
    report_diagnostics
    exit 1
fi
# Any additional unresolved symbol is a broken negative control, not a
# successful demonstration of the missing writer contract.
report_diagnostics 2>"$scratch/missing-rendered.log"
if grep -Ei 'undefined symbol:|unresolved external symbol' "$scratch/missing-rendered.log" |
    grep -vF 'LIMEN_INSTRUCTION_PUBLICATION' >/dev/null; then
    report_diagnostics
    exit 1
fi
printf 'Platform assembly compiler/linker contracts passed on %s / %s\n' "$target" "$profile"
