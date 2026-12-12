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
        metal/src/processor/execution/dispatch_aarch64/cooperative.rs|metal/src/processor/execution/dispatch_aarch64/continuation.rs|metal/src/processor/execution/dispatch_aarch64/runtime/*|metal/src/processor/execution/dispatch_aarch64/terminal.rs|metal/src/processor/execution/dispatch_x86_64/cooperative.rs|metal/src/processor/execution/dispatch_x86_64/continuation.rs|metal/src/processor/execution/dispatch_x86_64/runtime/*|metal/src/processor/execution/dispatch_x86_64/terminal.rs|metal/src/processor/executor/x86_64/entry.rs|metal/src/processor/executor/aarch64/entry.rs|metal/src/processor/executor/x86_64/minor.rs|metal/src/processor/executor/x86_64/major.rs|metal/src/processor/executor/x86_64/mod.rs|metal/src/processor/executor/aarch64/minor.rs|metal/src/processor/executor/aarch64/major.rs|metal/src/processor/executor/aarch64/mod.rs|metal/src/processor/executor/x86_64/local.rs|metal/src/processor/executor/x86_64/protection.rs|metal/src/processor/executor/aarch64/local.rs|metal/src/processor/executor/aarch64/protection.rs|metal/src/firmware/psci/native.rs|metal/src/interrupt/x86_64/*/native.rs|metal/src/interrupt/aarch64/*/native.rs|metal/src/memory/mmu/internal/x86_64/installation.rs|metal/src/memory/mmu/internal/aarch64/installation.rs|metal/src/chrono/aarch64/counter.rs|metal/src/chrono/x86_64/counter.rs)
            ;;
        metal/src/boot/handoff/uefi.rs|metal/src/firmware/uefi/loader.rs|metal/src/processor/description/aarch64/*|metal/src/processor/description/x86_64/*|metal/src/processor/execution/dispatch_aarch64/profile.rs|metal/src/processor/execution/dispatch_aarch64/mod.rs|metal/src/processor/execution/dispatch_x86_64/profile.rs|metal/src/processor/execution/dispatch_x86_64/mod.rs|metal/src/firmware/psci/mod.rs|metal/src/firmware/treaty/psci.rs|metal/src/interrupt/x86_64/*|metal/src/interrupt/aarch64/*|metal/src/memory/mmu/internal/x86_64/*|metal/src/memory/mmu/internal/aarch64/*|metal/src/chrono/aarch64/description.rs|metal/src/chrono/x86_64/description.rs)
            host=true ;;
        metal/platform/riscv64/linker.ld)
            riscv64=true ;;
        metal/riscv64/*|metal/platform/*|verify/processor/*)
            riscv64=true ;;
        metal/src/*|metal/tests/*|metal/build.rs|metal/Cargo.toml)
            host=true; riscv64=true ;;
        server/src/*)
            host=true; riscv64=true ;;
        server/tests/metal/sync/contracts.*|server/tests/entry/boot/contracts.*)
            riscv64=true ;;
        verify/runner/*|verify/build/*|verify/Cargo.toml|verify/Cargo.lock|verify/qemu.version|server/tests/entry/boot/fault/*|verify/guest/platform.rs)
            runner=true ;;
        server/tests/metal/sync/collected/*|verify/guest/*|verify/image/*|server/benches/*)
            ;;
        server/tests/*)
            host=true ;;
    esac
done
if [[ $full == true ]]; then host=true; runner=true; riscv64=true; fi
jq -cn --argjson host "$host" --argjson runner "$runner" --argjson riscv64 "$riscv64" '
    {$host, $runner, $riscv64}'
