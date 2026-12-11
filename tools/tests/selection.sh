#!/usr/bin/env bash
# Exercise Host check scope, not target-test selection.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
git init -q
git config user.name test
git config user.email test@localhost
git commit --allow-empty -qm baseline
base=$(git rev-parse HEAD)
checks="$root/tools/tests/checks.sh"

scope() {
    local path=$1 predicate=$2
    git reset --hard -q "$base"
    mkdir -p "$(dirname "$path")"
    echo >>"$path"
    git add .
    git commit -qm change
    bash "$checks" . "$base" | jq -e "$predicate" >/dev/null
}
bash "$checks" . | jq -e '.host and .runner and .riscv64' >/dev/null
scope server/src/basis/execution.rs '.host and .riscv64 and (.runner | not)'
scope metal/platform/riscv64/linker.ld '.riscv64 and ((.host or .runner) | not)'
scope metal/src/processor/protection.rs '.host and .riscv64 and (.runner | not)'
scope metal/riscv64/standard/src/processor/protection.rs '.riscv64 and ((.host or .runner) | not)'
scope server/verify/processor/server-guest/src/main.rs '.riscv64 and ((.host or .runner) | not)'
scope server/src/metal/platform/handoff/uefi.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/platform/handoff/sbi.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/platform/handoff/mod.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/memory/mmu/internal/aarch64/installation.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/memory/mmu/internal/x86_64/installation.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/memory/mmu/internal/aarch64/description.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/memory/mmu/internal/x86_64/format.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/memory/mmu/internal/installation.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/memory/mmu/internal/riscv64/installation.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/memory/mmu/external/vtd/registers.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/memory/mmu/sv/mod.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/chrono/riscv64/counter.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/chrono/aarch64/counter.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/chrono/x86_64/counter.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/chrono/x86_64/description.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/chrono/hpet/counter.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/chrono/hpet/mod.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/execution/aarch64/profile.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/processor/execution/x86_64/profile.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/processor/execution/aarch64/runtime/material.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/execution/aarch64/runtime/installation.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/execution/aarch64/runtime/capture.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/execution/x86_64/runtime/material.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/execution/x86_64/runtime/installation.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/execution/x86_64/runtime/capture.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/description/x86_64/descriptor.rs '.host and ((.runner or .riscv64) | not)'
scope server/src/metal/processor/execution/riscv64/runtime/installation.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/execution/riscv64/continuation.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/execution/continuation.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/execution/dispatcher.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/execution/runtime/mod.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/executor/x86_64/major.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/executor/x86_64/entry.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/executor/aarch64/minor.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/executor/aarch64/mod.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/executor/x86_64/local.rs '((.host or .runner or .riscv64) | not)'
scope metal/aarch64/src/processor/protection.rs '((.host or .runner or .riscv64) | not)'
scope metal/x86_64/src/processor/protection.rs '((.host or .runner or .riscv64) | not)'
scope server/src/metal/processor/executor/local/protection.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/executor/riscv64/major.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/processor/executor/startup/entry.rs '.host and .riscv64 and (.runner | not)'
scope server/src/metal/platform/boot/admission.rs '.host and .riscv64 and (.runner | not)'
scope server/verify/Cargo.toml '.runner and ((.host or .riscv64) | not)'
scope server/verify/Cargo.lock '.runner and ((.host or .riscv64) | not)'
scope server/verify/qemu.version '.runner and ((.host or .riscv64) | not)'
scope server/verify/runner/platform.rs '.runner and ((.host or .riscv64) | not)'
scope server/verify/runner/observe/tests/transport.rs '.runner and ((.host or .riscv64) | not)'
scope server/verify/image/tests/boot.rs '((.host or .runner or .riscv64) | not)'
scope server/benches/metal/sync/local.rs '((.host or .runner or .riscv64) | not)'
scope server/verify/guest/platform.rs '.runner and ((.host or .riscv64) | not)'
scope server/verify/guest/entry.rs '((.host or .runner or .riscv64) | not)'
scope server/verify/build/link.rs '.runner and ((.host or .riscv64) | not)'
scope server/verify/build/Cargo.toml '.runner and ((.host or .riscv64) | not)'
scope server/verify/image/Cargo.toml '((.host or .runner or .riscv64) | not)'
scope server/verify/image/tests/sync.rs '((.host or .runner or .riscv64) | not)'
scope server/verify/image/benches/sync.rs '((.host or .runner or .riscv64) | not)'
scope server/verify/image/riscv64/tests/extensions-f.rs '((.host or .runner or .riscv64) | not)'
scope server/tests/metal/sync/collected/leaf.rs '((.host or .runner or .riscv64) | not)'
scope server/verify/image/elf/linker.ld '((.host or .runner or .riscv64) | not)'
scope server/tests/entry/boot/fault/mod.rs '.runner and ((.host or .riscv64) | not)'
scope server/tests/entry/boot/fault/riscv64.rs '.runner and ((.host or .riscv64) | not)'
scope treaty/src/model/address.rs '.host and .runner and .riscv64'
echo 'host check scope contracts passed'
