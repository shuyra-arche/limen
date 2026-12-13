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
scope server/src/basis/room/occupancy.rs '.host and .riscv64 and (.runner | not)'
scope client/src/lib.rs '.host and .riscv64 and (.runner | not)'
scope metal/image/profile.rs '.host and .riscv64 and .runner'
scope metal/platform/riscv64/linker.ld '.riscv64 and ((.host or .runner) | not)'
scope metal/src/processor/protection.rs '.host and .riscv64 and (.runner | not)'
scope metal/riscv64/standard/src/processor/protection.rs '.host and .riscv64 and (.runner | not)'
scope verify/processor/server-guest/src/main.rs '.riscv64 and ((.host or .runner) | not)'
scope metal/src/boot/handoff/uefi.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/boot/handoff/sbi.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/boot/handoff/mod.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/memory/mmu/internal/aarch64/installation.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/memory/mmu/internal/x86_64/installation.rs '((.host or .runner or .riscv64) | not)'
scope metal/aarch64/src/mmu/description.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/memory/mmu/internal/x86_64/format.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/memory/mmu/internal/installation.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/memory/mmu/internal/riscv64/installation.rs '.host and .riscv64 and (.runner | not)'
scope metal/x86_64/src/mmu/vtd/registers.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/memory/mmu/sv/mod.rs '.host and .riscv64 and (.runner | not)'
scope metal/riscv64/standard/src/chrono/counter.rs '.host and .riscv64 and (.runner | not)'
scope metal/aarch64/src/chrono/counter.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/chrono/counter.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/chrono/description.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/chrono/hpet/counter.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/chrono/hpet/mod.rs '.host and ((.runner or .riscv64) | not)'
scope metal/riscv64/standard/src/processor/execution/profile.rs '.host and .riscv64 and (.runner | not)'
scope metal/aarch64/src/psci.rs '.host and ((.runner or .riscv64) | not)'
scope metal/riscv64/standard/src/sbi.rs '.host and .riscv64 and (.runner | not)'
scope server/tests/metal/processor/capture.rs '.riscv64 and ((.host or .runner) | not)'
scope server/tests/metal/chrono/contracts.rs '.riscv64 and ((.host or .runner) | not)'
scope server/tests/metal/interrupt/treaty/timer.rs '.riscv64 and ((.host or .runner) | not)'
scope metal/aarch64/src/processor/execution/profile.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/processor/execution/profile.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_aarch64/runtime/material.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_aarch64/runtime/installation.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_aarch64/runtime/capture.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_x86_64/runtime/material.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_x86_64/runtime/installation.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_x86_64/runtime/capture.rs '((.host or .runner or .riscv64) | not)'
scope metal/x86_64/src/processor/descriptor.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/processor/execution/dispatch_riscv64/runtime/installation.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/execution/dispatch_riscv64/continuation.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/execution/continuation.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/execution/dispatcher.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/execution/runtime/mod.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/executor/x86_64/major.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/executor/x86_64/entry.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/executor/aarch64/minor.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/executor/aarch64/mod.rs '((.host or .runner or .riscv64) | not)'
scope metal/src/processor/executor/x86_64/local.rs '((.host or .runner or .riscv64) | not)'
scope metal/aarch64/src/processor/protection.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/processor/protection.rs '.host and ((.runner or .riscv64) | not)'
scope metal/src/processor/executor/local/protection.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/executor/riscv64/entry.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/processor/executor/startup/entry.rs '.host and .riscv64 and (.runner | not)'
scope metal/src/boot/admission.rs '.host and .riscv64 and (.runner | not)'
scope verify/Cargo.toml '.runner and ((.host or .riscv64) | not)'
scope verify/Cargo.lock '.runner and ((.host or .riscv64) | not)'
scope verify/qemu.version '.runner and ((.host or .riscv64) | not)'
scope verify/runner/platform.rs '.runner and ((.host or .riscv64) | not)'
scope verify/runner/observe/tests/transport.rs '.runner and ((.host or .riscv64) | not)'
scope verify/image/tests/boot.rs '((.host or .runner or .riscv64) | not)'
scope server/benches/utils/sync/local.rs '((.host or .runner or .riscv64) | not)'
scope verify/guest/platform.rs '.runner and ((.host or .riscv64) | not)'
scope verify/image/guest/entry.rs '((.host or .runner or .riscv64) | not)'
scope verify/build/link.rs '.runner and ((.host or .riscv64) | not)'
scope verify/build/Cargo.toml '.runner and ((.host or .riscv64) | not)'
scope verify/image/Cargo.toml '((.host or .runner or .riscv64) | not)'
scope verify/image/tests/sync.rs '((.host or .runner or .riscv64) | not)'
scope verify/image/benches/sync.rs '((.host or .runner or .riscv64) | not)'
scope verify/image/riscv64/tests/extensions-f.rs '((.host or .runner or .riscv64) | not)'
scope server/tests/utils/sync/collected/leaf.rs '((.host or .runner or .riscv64) | not)'
scope verify/image/elf/linker.ld '((.host or .runner or .riscv64) | not)'
scope server/tests/entry/boot/fault/mod.rs '.runner and ((.host or .riscv64) | not)'
scope server/tests/entry/boot/fault/riscv64.rs '.runner and ((.host or .riscv64) | not)'
scope treaty/src/model/address.rs '.host and .runner and .riscv64'
echo 'host check scope contracts passed'
scope metal/riscv64/standard/src/mmu/format.rs '.host and .riscv64 and (.runner | not)'
scope metal/aarch64/src/interrupt/gic/mod.rs '.host and ((.runner or .riscv64) | not)'
scope metal/x86_64/src/interrupt/apic/mod.rs '.host and ((.runner or .riscv64) | not)'
