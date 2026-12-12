#!/usr/bin/env bash
# Verify the build script's actual Cargo directives for each image profile.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

rustc --edition 2024 -D warnings "$root/metal/platform/build.rs" -o "$scratch/platform"
build() {
    TARGET=$1 CARGO_CFG_TARGET_ARCH=$2 CARGO_CFG_TARGET_OS=$3 "$scratch/build"
}

directives() {
    awk '/^cargo::rustc-cfg=|^cargo::metadata=|^cargo::rerun-if-changed=.*linker\.ld$/ { gsub(/\\/, "/"); print }'
}

linker="$root/metal/platform/riscv64/linker.ld"
[[ -f "$linker" ]]
for package in server metal verify/kernel; do
    rustc --edition 2024 -D warnings "$root/$package/build.rs" -o "$scratch/build"
    riscv64=$(build riscv64gc-unknown-none-elf riscv64 none | directives)
    expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_target' 'cargo::rustc-cfg=limen_handoff="sbi"' \
        'cargo::rustc-cfg=limen_firmware="sbi"' 'cargo::rustc-cfg=limen_image="elf"')
    [[ $riscv64 == "$expected" ]]

    expected=$(printf '%s\n' 'cargo::rustc-cfg=limen_target' 'cargo::rustc-cfg=limen_handoff="uefi"' \
        'cargo::rustc-cfg=limen_image="pecoff"')
    [[ $(build x86_64-unknown-uefi x86_64 uefi | directives) == "$expected" ]]
    [[ $(build aarch64-unknown-uefi aarch64 uefi | directives) == "$expected" ]]

    [[ -z $(build x86_64-unknown-linux-gnu x86_64 linux | directives) ]]
    [[ -z $(build aarch64-apple-darwin aarch64 macos | directives) ]]
    [[ -z $(build x86_64-unknown-none x86_64 none | directives) ]]
    [[ -z $(build aarch64-unknown-none aarch64 none | directives) ]]
    [[ -z $(build riscv64imac-unknown-none-elf riscv64 none | directives) ]]
    [[ -z $(build x86_64-unknown-uefi x86_64 none | directives) ]]
    [[ -z $(build aarch64-unknown-uefi x86_64 uefi | directives) ]]
done
platform() {
    TARGET=$1 CARGO_CFG_TARGET_ARCH=$2 CARGO_CFG_TARGET_OS=$3 CARGO_MANIFEST_DIR="$root/metal/platform" "$scratch/platform" |
        awk '/^cargo::metadata=/ { gsub(/\\/, "/"); print }'
}
expected=$(printf '%s\n' 'cargo::metadata=image_format=elf' 'cargo::metadata=handoff=sbi' \
    "cargo::metadata=elf_linker=$linker" 'cargo::metadata=image_load=0x80200000' \
    'cargo::metadata=dtb_window_end=0x88000000')
[[ $(platform riscv64gc-unknown-none-elf riscv64 none) == "$expected" ]]
expected=$(printf '%s\n' 'cargo::metadata=image_format=pecoff' 'cargo::metadata=handoff=uefi')
[[ $(platform aarch64-unknown-uefi aarch64 uefi) == "$expected" ]]
[[ $(platform x86_64-unknown-uefi x86_64 uefi) == "$expected" ]]
[[ -z $(platform x86_64-unknown-linux-gnu x86_64 linux) ]]
[[ -z $(platform riscv64imac-unknown-none-elf riscv64 none) ]]
[[ -z $(platform aarch64-unknown-uefi x86_64 uefi) ]]
[[ -z $(platform x86_64-unknown-uefi x86_64 none) ]]

# Exercise each actual consumer with its direct Platform image metadata.
CARGO_MANIFEST_DIR="$root/verify/build" \
    rustc --edition 2024 -D warnings --crate-name verification_build --crate-type rlib \
        "$root/verify/build/link.rs" -o "$scratch/libverification_build.rlib"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/verify/build/image.rs" -o "$scratch/image"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/verify/guest/build.rs" -o "$scratch/guest"
rustc --edition 2024 -D warnings \
    --extern verification_build="$scratch/libverification_build.rlib" \
    "$root/verify/image/guest/uefi/build.rs" -o "$scratch/uefi"
consumer() {
    local kind=$1
    shift
    env -u TARGET -u DEP_METAL_PLATFORM_IMAGE_FORMAT -u DEP_METAL_PLATFORM_HANDOFF \
        -u DEP_METAL_PLATFORM_ELF_LINKER -u DEP_METAL_PLATFORM_IMAGE_LOAD \
        -u DEP_METAL_PLATFORM_DTB_WINDOW_END "$@" "$scratch/$kind"
}
compile_cfg() {
    awk '/^cargo::rustc-cfg=/'
}
link_args() {
    awk '/^cargo::rustc-link-arg=/ { gsub(/\\/, "/"); print }'
}
elf=(TARGET=riscv64gc-unknown-none-elf DEP_METAL_PLATFORM_IMAGE_FORMAT=elf \
    DEP_METAL_PLATFORM_HANDOFF=sbi DEP_METAL_PLATFORM_ELF_LINKER="$linker" \
    DEP_METAL_PLATFORM_IMAGE_LOAD=0x80200000 DEP_METAL_PLATFORM_DTB_WINDOW_END=0x88000000)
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
    "cargo::rustc-link-arg=-T$linker" \
    "cargo::rustc-link-arg=-T$root/verify/image/elf/linker.ld" \
    'cargo::rustc-link-arg=--entry=limen_test_image_entry' \
    'cargo::rustc-link-arg=--wrap=limen_switch_context' \
    'cargo::rustc-link-arg=--undefined=__real_limen_switch_context')
[[ $(link_args <<<"$image") == "$expected" ]]
[[ -f "$root/verify/image/elf/linker.ld" ]]

for target in aarch64-unknown-uefi x86_64-unknown-uefi; do
    case "$target" in
        aarch64-unknown-uefi) environment=aarch64-uefi-virt ;;
        x86_64-unknown-uefi) environment=x86_64-uefi-q35 ;;
    esac
    pe=(TARGET="$target" DEP_METAL_PLATFORM_IMAGE_FORMAT=pecoff DEP_METAL_PLATFORM_HANDOFF=uefi)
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
    reject "$kind" TARGET=riscv64gc-unknown-none-elf DEP_METAL_PLATFORM_IMAGE_FORMAT=elf \
        DEP_METAL_PLATFORM_ELF_LINKER="$linker"
    reject "$kind" TARGET=aarch64-unknown-uefi DEP_METAL_PLATFORM_HANDOFF=uefi
    reject "$kind" TARGET=riscv64gc-unknown-none-elf \
        DEP_METAL_PLATFORM_IMAGE_FORMAT=elf DEP_METAL_PLATFORM_HANDOFF=sbi
    reject "$kind" "${elf[@]}" DEP_METAL_PLATFORM_ELF_LINKER=
    reject "$kind" "${elf[@]}" DEP_METAL_PLATFORM_IMAGE_LOAD=
    reject "$kind" "${elf[@]}" DEP_METAL_PLATFORM_DTB_WINDOW_END=
    reject "$kind" "${elf[@]}" DEP_METAL_PLATFORM_HANDOFF=uefi
    reject "$kind" TARGET=aarch64-unknown-uefi \
        DEP_METAL_PLATFORM_IMAGE_FORMAT=pecoff DEP_METAL_PLATFORM_HANDOFF=sbi
    reject "$kind" "${pe[@]}" DEP_METAL_PLATFORM_ELF_LINKER="$linker"
    reject "$kind" "${elf[@]}" TARGET=aarch64-unknown-uefi
    reject "$kind" "${pe[@]}" TARGET=riscv64gc-unknown-none-elf
    reject "$kind" "${elf[@]}" TARGET=riscv64imac-unknown-none-elf
    reject "$kind" "${elf[@]}" TARGET=
done
reject uefi
reject uefi "${elf[@]}"
echo 'build profile contracts passed'
