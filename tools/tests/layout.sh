#!/usr/bin/env bash
set -euo pipefail
checker=$(cd "$(dirname "$0")/.." && pwd)/check-layout.sh
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
git init -q
mkdir -p api/src/memory verify/image/cell/space 'tools/with space'
touch api/src/memory/mod.rs api/src/memory/activity.rs api/src/other.rs
touch verify/image/cell/space/mod.rs 'tools/with space/main.rs'
git add .
bash "$checker"
# Untracked paths do not change the index contract.
touch api/src/memory.rs
bash "$checker"
git add api/src/memory.rs
if bash "$checker" 2>errors; then
    echo 'missed staged source conflict' >&2; exit 1
fi
grep -q 'api/src/memory.rs' errors
git rm -q --cached api/src/memory.rs
bash "$checker"
# ISA selection and direct provider calls stay in the Metal implementation.
mkdir -p server/src/{basis/room,cross,custody,entry/hook,metal/processor}
printf '%s\n' '#[cfg(target_arch = "riscv64")]' > server/src/metal/processor/native.rs
git add server/src/metal
if bash "$checker" 2>errors; then
    echo 'accepted a second Metal tree' >&2; exit 1
fi
grep -q 'second Metal' errors
mkdir -p metal/src
git mv server/src/metal/processor metal/src/
bash "$checker"
# The shared crate must not regain native instructions or a provider import.
printf '%s\n' 'unsafe { core::arch::asm!("nop") };' > metal/src/processor/inline.rs
printf '%s\n' 'use metal_x86_64::processor;' > metal/src/processor/backend.rs
git add metal/src
if bash "$checker" >errors 2>&1; then
    echo 'accepted native implementation in shared Metal' >&2; exit 1
fi
grep -q 'metal/src/processor/inline.rs' errors
grep -q 'metal/src/processor/backend.rs' errors
mkdir -p metal/x86_64/src/processor
git mv metal/src/processor/backend.rs verify/image/backend.rs
git mv metal/src/processor/inline.rs metal/x86_64/src/processor/
bash "$checker"
# The Cross occupancy module has its own entry. Entry may use the generic
# Units contract and a Treaty module alongside it in one grouped import.
printf '%s\n' 'use super::{Error, entry::OrdinaryEntry};' \
    'use crate::{cross::occupancy::entry, basis::unit};' > server/src/cross/local.rs
printf '%s\n' 'use {limen_treaty::routing::Selector, crate::units::{request::Grant, contract::Input}};' > server/src/entry/generic.rs
git add server/src
bash "$checker"
printf '%s\n' 'use crate::{basis::{care, mapping}, utils::index};' > server/src/custody/local.rs
git add server/src/custody/local.rs
bash "$checker"
printf '%s\n' 'use crate::{' '    custody as native,' '};' > server/src/basis/room/reverse.rs
printf '%s\n' 'use crate::{basis::unit, cross::continuation};' > server/src/custody/execution.rs
printf '%s\n' 'use crate::{entry::boot};' > server/src/care.rs
printf '%s\n' 'use crate::{units as service};' > server/src/span.rs
printf '%s\n' 'use crate::{units::request::Routes};' > server/src/cross/group.rs
printf '%s\n' 'pub(crate) use crate::{' '    basis::unit,' '    entry as hooks,' '};' > server/src/cross/layers.rs
printf '%s\n' 'use crate::units::execution::ExecutionProvider;' > server/src/entry/submit.rs
printf '%s\n' 'use crate::units::communication::sign::SignProvider;' > server/src/entry/wait.rs
printf '%s\n' 'use crate::{' '    units::{request::Grant, communication as services},' '};' > server/src/entry/group.rs
printf '%s\n' 'use limen_treaty::{routing::Buffer, units::execution};' > server/src/entry/treaty.rs
printf '%s\n' 'let _ = Contract::Sign;' > server/src/entry/special.rs
printf '%s\n' 'use crate::units::contract::Contract::{Execution, Sign};' > server/src/entry/variant.rs
git add server/src
# Index-only checks must see the violation even after a worktree edit.
printf '%s\n' 'use crate::units::request::Routes;' > server/src/entry/submit.rs
if bash "$checker" >errors 2>&1; then
    echo 'missed service or reverse-layer dependency' >&2; exit 1
fi
for path in basis/room/reverse custody/execution care span cross/{group,layers} entry/{submit,wait,group,treaty,special,variant}; do
    grep -Fq "server/src/$path.rs" errors || { echo "missed $path" >&2; exit 1; }
done
git rm -qf server/src/{basis/room/reverse,custody/execution,care,span}.rs server/src/cross/{group,layers}.rs server/src/entry/{submit,wait,group,treaty,special,variant}.rs
mkdir -p server/src/basis/room
bash "$checker"
printf '%s\n' '#[cfg(all(' '    target_arch = "aarch64",' '    limen_image = "elf"' '))]' > server/src/basis/room/park.rs
printf '%s\n' 'use metal::memory::{riscv64::context::Context};' > server/src/custody/fault.rs
printf '%s\n' '#[cfg(any(limen_image = "elf", test))]' > server/src/basis/room/model.rs
printf '%s\n' 'use metal::processor::x86_64;' > server/src/entry/hook/mod.rs
mkdir -p server/src/utils/allocator
printf '%s\n' 'use metal_riscv64::mmu;' > server/src/utils/allocator/native.rs
printf '%s\n' 'use crate::units::request;' > server/src/cross/reverse.rs
printf '%s\n' 'use limen_treaty::units::communication;' > server/src/entry/operation.rs
git add server/src
if bash "$checker" >errors 2>&1; then
    echo 'missed ISA dependency above Metal' >&2; exit 1
fi
grep -q 'server/src/basis/room/model.rs' errors
grep -q 'server/src/basis/room/park.rs' errors
grep -q 'server/src/custody/fault.rs' errors
grep -q 'server/src/entry/hook/mod.rs' errors
grep -q 'server/src/utils/allocator/native.rs' errors
grep -q 'server/src/cross/reverse.rs' errors
grep -q 'server/src/entry/operation.rs' errors
git rm -qrf server/src/{basis,cross,entry,utils}
# Nested guests, spaces and non-Rust directory children are included.
touch verify/image/cell/space.rs 'tools/with space.rs'
git add tools verify
if bash "$checker" 2>errors; then
    echo 'missed nested guest conflict' >&2; exit 1
fi
grep -q 'verify/image/cell/space.rs' errors
grep -Fq 'tools/with\ space.rs' errors
echo 'layout checker contracts passed'
