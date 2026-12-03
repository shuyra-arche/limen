#!/usr/bin/env bash
# Verify the build script's actual Cargo directives for each image profile.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

rustc --edition 2024 -D warnings "$root/server/build.rs" -o "$scratch/build"
build() {
    TARGET=$1 CARGO_CFG_TARGET_ARCH=$2 CARGO_CFG_TARGET_OS=$3 \
        CARGO_MANIFEST_DIR="$root/server" "$scratch/build"
}

directives() {
    awk '/^cargo::rustc-cfg=|^cargo::metadata=|^cargo::rerun-if-changed=src\//'
}

linker=src/metal/platform/image/elf/riscv64/linker.ld
[[ -f "$root/server/$linker" ]]
riscv64=$(build riscv64gc-unknown-none-elf riscv64 none | directives)
expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_target' 'cargo::rustc-cfg=limen_handoff="sbi"' \
    'cargo::metadata=handoff=sbi' 'cargo::rustc-cfg=limen_firmware="sbi"' \
    'cargo::rustc-cfg=limen_cooperative' \
    'cargo::rustc-cfg=limen_image="elf"' 'cargo::metadata=image_format=elf' \
    "cargo::rerun-if-changed=$linker" "cargo::metadata=linker_script=$root/server/$linker")
[[ $riscv64 == "$expected" ]]

expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_target' 'cargo::rustc-cfg=limen_handoff="uefi"' \
    'cargo::metadata=handoff=uefi' 'cargo::rustc-cfg=limen_cooperative' \
    'cargo::rustc-cfg=limen_image="pecoff"' 'cargo::metadata=image_format=pecoff')
[[ $(build x86_64-unknown-uefi x86_64 uefi | directives) == "$expected" ]]
[[ $(build aarch64-unknown-uefi aarch64 uefi | directives) == "$expected" ]]

[[ -z $(build x86_64-unknown-linux-gnu x86_64 linux | directives) ]]
[[ -z $(build aarch64-apple-darwin aarch64 macos | directives) ]]
[[ -z $(build x86_64-unknown-none x86_64 none | directives) ]]
[[ -z $(build aarch64-unknown-none aarch64 none | directives) ]]
[[ -z $(build riscv64imac-unknown-none-elf riscv64 none | directives) ]]
[[ -z $(build x86_64-unknown-uefi x86_64 none | directives) ]]
[[ -z $(build aarch64-unknown-uefi x86_64 uefi | directives) ]]
# Exercise each actual consumer with its direct dependency's image metadata.
CARGO_MANIFEST_DIR="$root/server/verify/build" \
    rustc --edition 2024 -D warnings --crate-name verification_build --crate-type rlib \
        "$root/server/verify/build/link.rs" -o "$scratch/libverification_build.rlib"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/server/verify/build/image.rs" -o "$scratch/image"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/server/verify/guest/build.rs" -o "$scratch/guest"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/server/verify/guest/uefi/build.rs" -o "$scratch/uefi"
consumer() {
    local kind=$1
    shift
    env -u TARGET -u DEP_LIMEN_SERVER_IMAGE_FORMAT -u DEP_LIMEN_SERVER_HANDOFF \
        -u DEP_LIMEN_SERVER_LINKER_SCRIPT "$@" "$scratch/$kind"
}
compile_cfg() {
    awk '/^cargo::rustc-cfg=/'
}
link_args() {
    awk '/^cargo::rustc-link-arg=/'
}
elf=(TARGET=riscv64gc-unknown-none-elf DEP_LIMEN_SERVER_IMAGE_FORMAT=elf \
    DEP_LIMEN_SERVER_HANDOFF=sbi DEP_LIMEN_SERVER_LINKER_SCRIPT="$root/server/$linker")
image=$(consumer image "${elf[@]}")
guest=$(consumer guest "${elf[@]}")
expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_handoff="sbi"' \
    'cargo::rustc-cfg=limen_guest_environment="riscv64-sbi-virt"')
[[ $(compile_cfg <<<"$image") == "$expected" ]]
[[ $(compile_cfg <<<"$guest") == "$expected" ]]
[[ -z $(link_args <<<"$guest") ]]
expected=$(printf '%s\n' 'cargo::rustc-link-arg=--undefined=LIMEN_TEST_PLATFORM' \
    'cargo::rustc-link-arg=--defsym=KERNEL_LOAD_ADDRESS=0x80200000' \
    'cargo::rustc-link-arg=--defsym=DTB_WINDOW_START=0x80200000' \
    'cargo::rustc-link-arg=--defsym=DTB_WINDOW_END=0x88000000' \
    "cargo::rustc-link-arg=-T$root/server/$linker" \
    "cargo::rustc-link-arg=-T$root/server/verify/image/elf/linker.ld" \
    'cargo::rustc-link-arg=--entry=limen_test_image_entry' \
    'cargo::rustc-link-arg=--wrap=limen_switch_context' \
    'cargo::rustc-link-arg=--undefined=__real_limen_switch_context')
[[ $(link_args <<<"$image") == "$expected" ]]
[[ -f "$root/server/verify/image/elf/linker.ld" ]]

for target in aarch64-unknown-uefi x86_64-unknown-uefi; do
    case "$target" in
        aarch64-unknown-uefi) environment=aarch64-uefi-virt ;;
        x86_64-unknown-uefi) environment=x86_64-uefi-q35 ;;
    esac
    pe=(TARGET="$target" DEP_LIMEN_SERVER_IMAGE_FORMAT=pecoff DEP_LIMEN_SERVER_HANDOFF=uefi)
    image=$(consumer image "${pe[@]}")
    guest=$(consumer guest "${pe[@]}")
    fixture=$(consumer uefi "${pe[@]}")
    expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_handoff="uefi"' \
        "cargo::rustc-cfg=limen_guest_environment=\"$environment\"")
    [[ $(compile_cfg <<<"$image") == "$expected" ]]
    [[ $(compile_cfg <<<"$guest") == "$expected" ]]
    [[ $(link_args <<<"$image") == 'cargo::rustc-link-arg=/include:LIMEN_TEST_PLATFORM' ]]
    [[ -z $(link_args <<<"$guest") ]]
    [[ -z $(link_args <<<"$fixture") ]]
done

reject() {
    if consumer "$@" >"$scratch/rejected" 2>&1; then
        echo "unsupported image contract was accepted: $*" >&2
        exit 1
    fi
}
for kind in image guest; do
    reject "$kind"
    reject "$kind" TARGET=riscv64gc-unknown-none-elf DEP_LIMEN_SERVER_IMAGE_FORMAT=elf \
        DEP_LIMEN_SERVER_LINKER_SCRIPT="$root/server/$linker"
    reject "$kind" TARGET=aarch64-unknown-uefi DEP_LIMEN_SERVER_HANDOFF=uefi
    reject "$kind" TARGET=riscv64gc-unknown-none-elf \
        DEP_LIMEN_SERVER_IMAGE_FORMAT=elf DEP_LIMEN_SERVER_HANDOFF=sbi
    reject "$kind" "${elf[@]}" DEP_LIMEN_SERVER_LINKER_SCRIPT=
    reject "$kind" "${elf[@]}" DEP_LIMEN_SERVER_HANDOFF=uefi
    reject "$kind" TARGET=aarch64-unknown-uefi \
        DEP_LIMEN_SERVER_IMAGE_FORMAT=pecoff DEP_LIMEN_SERVER_HANDOFF=sbi
    reject "$kind" "${pe[@]}" DEP_LIMEN_SERVER_LINKER_SCRIPT="$root/server/$linker"
    reject "$kind" "${elf[@]}" TARGET=aarch64-unknown-uefi
    reject "$kind" "${pe[@]}" TARGET=riscv64gc-unknown-none-elf
    reject "$kind" "${elf[@]}" TARGET=riscv64imac-unknown-none-elf
    reject "$kind" DEP_LIMEN_SERVER_IMAGE_FORMAT=elf DEP_LIMEN_SERVER_HANDOFF=sbi \
        DEP_LIMEN_SERVER_LINKER_SCRIPT="$root/server/$linker"
done
reject uefi
reject uefi "${elf[@]}"
echo 'build profile contracts passed'
