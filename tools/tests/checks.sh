#!/usr/bin/env bash
# Select the workspace host suites, the verification runner, and RV64 contracts.
set -euo pipefail
root=$(cd "${1:-.}" && pwd)
source "$(dirname "$0")/changes.sh"
changed_paths "$root" "${2:-}"
host=false
runner=false
riscv64=false
for path in "${changed[@]}"; do
    case "$path" in
        rust-toolchain.toml|Cargo.toml|Cargo.lock|treaty/*|.cargo/*|server/Cargo.toml|server/build.rs|server/image/profile.rs|tools/tests/checks.sh|tools/tests/changes.sh|.github/workflows/check.yml)
            full=true ;;
        server/src/metal/processor/execution/aarch64/cooperative.rs|server/src/metal/processor/execution/aarch64/continuation.rs|server/src/metal/processor/execution/aarch64/runtime/*|server/src/metal/processor/execution/aarch64/terminal.rs|server/src/metal/processor/execution/x86_64/cooperative.rs|server/src/metal/processor/execution/x86_64/continuation.rs|server/src/metal/processor/execution/x86_64/runtime/*|server/src/metal/processor/execution/x86_64/terminal.rs|server/src/metal/processor/executor/x86_64/entry.rs|server/src/metal/processor/executor/aarch64/entry.rs|server/src/metal/processor/executor/x86_64/minor.rs|server/src/metal/processor/executor/x86_64/major.rs|server/src/metal/processor/executor/x86_64/mod.rs|server/src/metal/processor/executor/aarch64/minor.rs|server/src/metal/processor/executor/aarch64/major.rs|server/src/metal/processor/executor/aarch64/mod.rs|server/src/metal/processor/executor/x86_64/local.rs|server/src/metal/processor/executor/x86_64/protection.rs|server/src/metal/processor/executor/aarch64/local.rs|server/src/metal/processor/executor/aarch64/protection.rs|server/src/metal/platform/firmware/psci/native.rs|server/src/metal/interrupt/x86_64/*/native.rs|server/src/metal/interrupt/aarch64/*/native.rs|server/src/metal/memory/mmu/internal/x86_64/installation.rs|server/src/metal/memory/mmu/internal/aarch64/installation.rs|server/src/metal/chrono/aarch64/counter.rs|server/src/metal/chrono/x86_64/counter.rs)
            ;;
        server/src/metal/platform/handoff/uefi.rs|server/src/metal/platform/firmware/uefi/loader.rs|server/src/metal/processor/description/aarch64/*|server/src/metal/processor/description/x86_64/*|server/src/metal/processor/execution/aarch64/profile.rs|server/src/metal/processor/execution/aarch64/mod.rs|server/src/metal/processor/execution/x86_64/profile.rs|server/src/metal/processor/execution/x86_64/mod.rs|server/src/metal/platform/firmware/psci/mod.rs|server/src/metal/platform/firmware/treaty/psci.rs|server/src/metal/interrupt/x86_64/*|server/src/metal/interrupt/aarch64/*|server/src/metal/memory/mmu/internal/x86_64/*|server/src/metal/memory/mmu/internal/aarch64/*|server/src/metal/chrono/aarch64/description.rs|server/src/metal/chrono/x86_64/description.rs)
            host=true ;;
        metal/platform/riscv64/linker.ld)
            riscv64=true ;;
        metal/riscv64/*|metal/platform/*|server/verify/processor/*)
            riscv64=true ;;
        metal/src/*)
            host=true; riscv64=true ;;
        server/src/*)
            host=true; riscv64=true ;;
        server/tests/metal/sync/contracts.*|server/tests/entry/boot/contracts.*)
            riscv64=true ;;
        server/verify/runner/*|server/verify/build/*|server/verify/Cargo.toml|server/verify/Cargo.lock|server/verify/qemu.version|server/tests/entry/boot/fault/*|server/verify/guest/platform.rs)
            runner=true ;;
        server/tests/metal/sync/collected/*|server/verify/guest/*|server/verify/image/*|server/benches/*)
            ;;
        server/tests/*)
            host=true ;;
    esac
done
if [[ $full == true ]]; then host=true; runner=true; riscv64=true; fi
jq -cn --argjson host "$host" --argjson runner "$runner" --argjson riscv64 "$riscv64" '
    {$host, $runner, $riscv64}'
