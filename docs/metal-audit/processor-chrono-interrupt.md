# Processor, Chrono and Interrupt public-surface inventory

Source baseline: `8576b512222f54c6ca37c1b21f3bd69a78d75430`. This report covers `2158` canonical definition/member/implementation records and `176` re-export edges across the four recorded rustdoc targets. The definitions are grouped by source owner; aliases are attached to the same record.

The [complete TSV index](processor-chrono-interrupt.tsv) includes public methods, fields, variants, trait associated items, explicit local trait implementations and derived implementation records. [Metadata and alias edges](processor-chrono-interrupt.json) retain input hashes, counters and hand-checked witnesses. The raw rustdoc files are not committed.

## What the counts establish

- Definition enumeration follows the shared rustdoc reachability walker, including signature-only local types and type-alias forwarding. It is broader than a module/enum name list.
- Coverage is the union of the four recorded target configurations, not every possible future feature or cfg combination. Default-visibility enum/trait members and explicit trait impl records are retained because their contract is public through their owner.
- Source references are conservative syntax evidence: exact qualified paths, lexically scoped imports/re-exports, and declared trait implementations. They do not establish that a branch ran or that every target activates the caller.
- Receiver calls and field access require type resolution. The scanner never treats a matching `.read`, `.new`, `.clock` or field name as a resolved use. Selected members have separately reviewed typed witnesses.
- `member-unresolved` and `no-resolved-reference` mean that this procedure did not resolve a reference. They do **not** prove that the item has no repository consumer. External consumers are unassessed; none of these rows authorizes deletion.
- Family witnesses establish a real caller and owner for the family. They are not copied to every member as fictitious per-symbol call evidence. Derived traits and their generated members are listed separately from handwritten operations.

This completes the stated mechanical definition inventory for these domains. It does **not** complete the per-member call graph or all of issue #661 acceptance.

## Counts

| Record kind | Count |
| --- | ---: |
| `assoc_const` | 62 |
| `assoc_type` | 27 |
| `constant` | 26 |
| `enum` | 53 |
| `function` | 848 |
| `impl` | 528 |
| `macro` | 9 |
| `module` | 41 |
| `static` | 1 |
| `struct` | 126 |
| `struct_field` | 186 |
| `trait` | 42 |
| `type_alias` | 35 |
| `variant` | 174 |

Derived implementation/member records: **748**.

| Reference status | Count |
| --- | ---: |
| `common-only-reference` | 54 |
| `derived-contract;call-resolution-not-attempted` | 748 |
| `impl-relation;implicit-usage-unresolved` | 34 |
| `member-unresolved;external-unassessed` | 582 |
| `no-resolved-reference;external-unassessed` | 33 |
| `repository-reference` | 707 |

| Source role with resolved syntax evidence | Definition records |
| --- | ---: |
| Backend | 473 |
| Backend tests | 45 |
| Common Metal | 258 |
| Image | 37 |
| Image tests | 44 |
| Independent Guest | 46 |
| Metal tests | 65 |
| Server | 152 |
| Server benches | 28 |
| Server tests | 326 |

A definition may occur in more than one source role. An import, implementation or namespace prefix is recorded with its own evidence kind; none is silently relabeled as an executed call.

## Ownership and actual callers

### P1 — Processor native entry

**Roles:** Provider; Assembly ABI. **Records:** 196.

Native entry controls, startup tables, terminal observations and exact shared entry ABI offsets. Backend implementations own register effects; the common entry owner retains original resident storage and admission.

- [metal/aarch64/src/processor/terminal.rs:73](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/processor/terminal.rs#L73) — Native terminal assembly consumes the exact shared panic offset.
- [metal/x86_64/src/processor/terminal.rs:124](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/x86_64/src/processor/terminal.rs#L124) — Native terminal assembly addresses the original shared emergency-stack record.
- [metal/riscv64/standard/src/processor/startup.rs:4](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/processor/startup.rs#L4) — RV64 startup implements the shared entry shape.

### P2 — Processor native frame and execution ABI

**Roles:** Provider. **Records:** 146.

NativeSwitch, NativeFrame, NativeUser and ISA-specific Saved/Frame/UserFrame slots define the callback and storage ABI. A provider owns native register interpretation. Fixed common storage and typed binding preserve exact origin, size and alignment.

- [metal/riscv64/standard/src/processor/execution/mod.rs:95](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/processor/execution/mod.rs#L95) — Concrete RV64 ordinary switch provider.
- [metal/aarch64/src/processor/execution/mod.rs:167](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/processor/execution/mod.rs#L167) — Concrete AArch64 asynchronous frame provider.
- [metal/x86_64/src/processor/execution/user.rs:251](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/x86_64/src/processor/execution/user.rs#L251) — Concrete x86 User representation provider.

### P3 — Processor image assembly

**Roles:** Assembly. **Records:** 15.

Image selection macros and their hidden expansion helpers bind original providers. Alias exports do not create another runtime owner. Root macro paths remain compatibility paths.

- [verify/processor/uefi-guest/src/main.rs:29](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/processor/uefi-guest/src/main.rs#L29) — Independent production Server Image selects the local register provider.
- [verify/processor/server-guest/src/main.rs:31](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/processor/server-guest/src/main.rs#L31) — RV64 production Server Image selects execution operations.
- [verify/image/guest/entry.rs:116](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/image/guest/entry.rs#L116) — Shared verification Image expands the selected execution provider.

### P4 — Processor local storage, protection and startup materials

**Roles:** Consumer; Provider; Assembly. **Records:** 123.

Original CPU-local storage, stacks, LocalSupply and protection have real cross-role consumers. Server supplies synchronization material; Image supplies residence and native masking/register providers. These are not moved wholesale into assembly.

- [server/src/utils/sync/local/mod.rs:80](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/utils/sync/local/mod.rs#L80) — Server implements its original local synchronization supply.
- [verify/image/guest/lib.rs:93](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/image/guest/lib.rs#L93) — Image combines resident storage with the selected masking provider.
- [server/src/entry/boot/minor.rs:8](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/boot/minor.rs#L8) — Server consumes the admitted minor and runtime entry.

### P5 — Processor dispatcher and continuation

**Roles:** Consumer. **Records:** 227.

Dispatch identity, continuation, local occupancy, stop windows and Leave/TimerRecovery records retain one original dispatcher. Host unavailable counterparts preserve the API shape but do not admit native execution.

- [server/src/cross/continuation/current.rs:10](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/continuation/current.rs#L10) — Server retains and reobserves its original native dispatcher.
- [server/src/basis/room/participation.rs:10](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/participation.rs#L10) — Room participation consumes the shared dispatch set.
- [server/src/cross/occupancy/charge/settlement.rs:15](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/occupancy/charge/settlement.rs#L15) — Fund settlement consumes exact leave and accounting evidence.

### P6 — Processor native capture and User adapters

**Roles:** Consumer; Provider adapter. **Records:** 303.

Common runtime Capture/Handler/Entry and target-specific User, timer, IPI and controller adapters retain their original frame and borrowed native owner until resume/settlement. ISA-specific callbacks do not become a universal User contract.

- [server/src/entry/hook/binding.rs:1](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/hook/binding.rs#L1) — Server hooks consume the installed capture boundary.
- [server/tests/metal/memory/mmu/riscv64/internal/owned/user_doorbell.rs:29](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/tests/metal/memory/mmu/riscv64/internal/owned/user_doorbell.rs#L29) — RV64 User scenario retains native doorbell/timer storage.
- [server/tests/metal/memory/mmu/riscv64/internal/owned/user_plic.rs:39](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/tests/metal/memory/mmu/riscv64/internal/owned/user_plic.rs#L39) — RV64 User controller scenario consumes the retained adapter.

### P7 — Processor extension custody

**Roles:** Consumer; Provider. **Records:** 30.

NativeSegment reset/run and Supply/Lease join the selected native extension owner with a Server continuation. Each admitted segment retains exact preservation material through pauses, migration and retirement.

- [metal/riscv64/standard/src/processor/execution/component/segment.rs:244](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/processor/execution/component/segment.rs#L244) — Backend implements the native segment preservation contract.
- [server/src/cross/continuation/segment.rs:50](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/continuation/segment.rs#L50) — Server continuation invokes its retained native segment supply.
- [metal/tests/processor/execution/extension.rs:32](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/tests/processor/execution/extension.rs#L32) — Public contract test protects suspended-owner material.

### P8 — Processor identity and CPU descriptions

**Roles:** Consumer; Provider admission. **Records:** 464.

CPU identities and ISA/status descriptions are observations used for native admission. A parsed status or feature record is not an authorization or a live processor ownership claim.

- [metal/riscv64/standard/src/interrupt/internal/timer/native.rs:16](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/internal/timer/native.rs#L16) — Timer admission verifies the original CPU and ISA source.
- [metal/aarch64/src/mmu/installation.rs:210](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/mmu/installation.rs#L210) — AArch64 translation admission checks the installed processor identity.
- [server/src/entry/boot/major.rs:99](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/boot/major.rs#L99) — Server boot constructs the accepted processor identity.

### P9 — Processor fault and program image

**Roles:** Consumer. **Records:** 89.

PageFaultReport/Cause/Origin and treaty::user::Image describe an observed fault or executable User entry. The type called Image is program metadata, not an Image assembly namespace.

- [server/src/units/loader.rs:19](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/units/loader.rs#L19) — Loader consumes program entry metadata.
- [server/src/cross/fault/qualification.rs:14](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/fault/qualification.rs#L14) — Fault qualification consumes the original report.
- [server/src/entry/hook/mod.rs:6](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/hook/mod.rs#L6) — Entry hook accepts the program image.

### P10 — Processor terminal and console

**Roles:** Consumer; Assembly. **Records:** 14.

The terminal/console facade consumes original output and resident emergency-entry material. Arming the secondary stack is a real Server boot operation; raw ABI support remains at processor::entry.

- [server/src/entry/boot/seal.rs:116](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/boot/seal.rs#L116) — Server boot seals the original emergency stack.
- [server/src/entry/boot/handoff.rs:41](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/entry/boot/handoff.rs#L41) — Boot retains the selected terminal capability.
- [verify/image/guest/uefi/virt.rs:47](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/image/guest/uefi/virt.rs#L47) — UEFI Image supplies original terminal resources.

### C1 — Chrono native counter contracts

**Roles:** Provider. **Records:** 10.

CounterRead/CounterFrequency and Register implement native reads and qualified frequency. Each provider must refer to its real admitted timebase; frequency is independent of loader choice.

- [metal/riscv64/standard/src/chrono/registers.rs:6](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/chrono/registers.rs#L6) — RV64 native source implements read operations.
- [metal/aarch64/src/chrono/counter.rs:60](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/chrono/counter.rs#L60) — AArch64 counter qualifies its original source and rate.
- [metal/x86_64/src/chrono/counter.rs:43](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/x86_64/src/chrono/counter.rs#L43) — x86 counter qualifies its original timebase.

### C2 — Chrono clock, sample, deadline and binding

**Roles:** Consumer; Provider admission. **Records:** 39.

Clock retains original processor/domain/rate; Sample and Deadline borrow that exact clock. BindError describes rejected qualification. Consumers must not compare or rebind arbitrary domains.

- [server/src/basis/sign/mod.rs:22](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/sign/mod.rs#L22) — Sign retains its original clock.
- [server/src/basis/room/fund/schedule.rs:38](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/schedule.rs#L38) — Fund checks deadlines against that clock.
- [metal/aarch64/src/chrono/counter.rs:36](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/chrono/counter.rs#L36) — Provider admission constructs the qualified Clock.

### C3 — Chrono timing and meter evidence

**Roles:** Consumer; Trusted admission. **Records:** 44.

TimingBounds/StopBounds remain caller-supplied proofs; LocalTiming checks their original clock and interval. DurationBounds and MeterReceipt carry conservative measurement evidence into settlement.

- [server/src/cross/participation/funded.rs:18](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/participation/funded.rs#L18) — Fund receives the original timing proof.
- [server/src/basis/room/fund/settlement.rs:46](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/settlement.rs#L46) — Settlement consumes the exact native meter evidence.
- [server/tests/basis/execution/fund_smp.rs:45](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/tests/basis/execution/fund_smp.rs#L45) — Native scenario supplies the timing profile; it is not a worst-case proof for physical hardware.

### I1 — Interrupt receive and completion

**Roles:** Consumer; Provider. **Records:** 58.

Receive/HardwareClaim and exact ClaimId/ClaimConfirmation/Completion are shared across controllers. Original controller/context/source/round and unfinished completion stay with the native receiver.

- [metal/riscv64/standard/src/interrupt/external/plic/context.rs:529](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/external/plic/context.rs#L529) — PLIC implements original claim completion.
- [metal/aarch64/src/interrupt/gic/cpu_interface/native.rs:350](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/aarch64/src/interrupt/gic/cpu_interface/native.rs#L350) — GIC implements its native claim completion.
- [metal/x86_64/src/interrupt/internal/apic/reception.rs:303](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/x86_64/src/interrupt/internal/apic/reception.rs#L303) — APIC binds an accepted vector without a fake destructive read.
- [server/src/units/communication/interrupt/delivery.rs:148](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/units/communication/interrupt/delivery.rs#L148) — Server receives identity; it does not take the controller completion authority.

### I2 — Interrupt routing, notification and reminders

**Roles:** Consumer; Provider. **Records:** 105.

RouteControl tracks original issue/confirmation/retirement. NotifyProcessor retains destination and issuance semantics. Reminder owns relative wake programming separately from absolute StopTimer coverage.

- [server/src/units/communication/interrupt/programming.rs:371](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/units/communication/interrupt/programming.rs#L371) — Server coordinates the original route without native backend dependencies.
- [metal/x86_64/src/interrupt/internal/apic/ipi.rs:73](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/x86_64/src/interrupt/internal/apic/ipi.rs#L73) — x86 provider owns native IPI issuance.
- [server/src/cross/park/schedule.rs:47](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/park/schedule.rs#L47) — Deadline scheduling uses the admitted local reminder.

### I3 — Interrupt absolute stop and native diagnostics

**Roles:** Consumer; Provider. **Records:** 135.

AbsoluteTimer/StopTimer retain the original comparator, clock and pending effect. StopSource changes only the diagnostic boundary; StopFailure copies a bounded typed diagnostic, never pending-effect or claim ownership.

- [server/src/cross/participation/funded.rs:36](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/participation/funded.rs#L36) — Fund borrows the erased boundary while retaining original comparator custody.
- [metal/riscv64/standard/src/interrupt/internal/timer/native.rs:331](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/internal/timer/native.rs#L331) — RV64 provider retains the actual pending effect.
- [metal/tests/interrupt/source.rs:222](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/tests/interrupt/source.rs#L222) — External public contract test covers a new diagnostic and recovery without reissuing writes.

### I4 — Supervisor register provider

**Roles:** Provider; Assembly bridge. **Records:** 20.

SupervisorRegisters and SupervisorOperations describe RV64 line operations. At this pinned revision the chosen table does not drive Sstc comparison; those two unused table callbacks must not be claimed as tested comparator replacement.

- [metal/riscv64/standard/src/interrupt/internal/supervisor.rs:9](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/internal/supervisor.rs#L9) — RV64 register implementation.
- [verify/image/riscv64/tests/providers/supervisor.rs:16](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/image/riscv64/tests/providers/supervisor.rs#L16) — Independent line provider replacement.
- [metal/riscv64/standard/src/interrupt/internal/timer/native.rs:41](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/internal/timer/native.rs#L41) — Sstc still uses the concrete backend at this revision.

### I5 — Supervisor line leases

**Roles:** Consumer; Native adapter. **Records:** 39.

Supervisor::take delivers original timer/external Reception leases once. Backend controllers borrow them; the common Processor Delivery record prevents duplicate admission. Dropping a lease does not prove hardware retirement.

- [metal/src/processor/executor/riscv64/local.rs:7](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/processor/executor/riscv64/local.rs#L7) — Common native CPU storage owns take-once delivery state.
- [metal/riscv64/standard/src/interrupt/external/plic/context.rs:11](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/external/plic/context.rs#L11) — PLIC borrows its original local external line.
- [server/tests/basis/execution/riscv_timer.rs:23](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/tests/basis/execution/riscv_timer.rs#L23) — Native scenario receives and lends the timer line.

### I6 — Supervisor software reception

**Roles:** Consumer; Native adapter. **Records:** 40.

Receiver/Wake and the local IPI Error preserve SSIE/SSIP and original mailbox obligations. This receiver is not the general controller Receive trait.

- [metal/src/processor/execution/dispatcher/mod.rs:267](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/processor/execution/dispatcher/mod.rs#L267) — Common dispatcher waits with the admitted software receiver.
- [server/tests/basis/execution/migration/sbi.rs:32](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/tests/basis/execution/migration/sbi.rs#L32) — SBI migration scenario consumes actual wake observations.
- [metal/src/processor/execution/riscv64/adapter/runtime/doorbell.rs:58](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/processor/execution/riscv64/adapter/runtime/doorbell.rs#L58) — RV64 User doorbell retains the original receiver.

### I7 — Supervisor User controller and timer contracts

**Roles:** Provider adapter; Consumer. **Records:** 56.

UserController/UserAccess/UserReceiver and UserTimer connect native PLIC/timer owners to RV64 User appointments. Signatures retain Reception and their native failure contracts; these are not universal controller traits.

- [metal/riscv64/standard/src/interrupt/external/plic/user.rs:53](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/external/plic/user.rs#L53) — PLIC implements the User receiver adapter.
- [metal/riscv64/standard/src/interrupt/internal/timer/native.rs:430](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/riscv64/standard/src/interrupt/internal/timer/native.rs#L430) — Native timer supplies its User appointment contract.
- [metal/src/processor/execution/riscv64/adapter/runtime/ext_appointment.rs:15](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/processor/execution/riscv64/adapter/runtime/ext_appointment.rs#L15) — User appointment retains the actual controller owner.

### I8 — Interrupt Image assembly

**Roles:** Assembly. **Records:** 2.

limen_supervisor_interrupts binds the selected native line provider. Hidden macro expansion support is separate from resident line leases, claims and completion.

- [verify/processor/server-guest/src/main.rs:32](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/processor/server-guest/src/main.rs#L32) — Independent production Server Image selects its line provider.
- [verify/image/guest/entry.rs:180](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/verify/image/guest/entry.rs#L180) — Shared verification Image binds the requested provider.

### N — Domain namespace

**Roles:** Navigation. **Records:** 3.

Public domain/module exports group their actual owners; a namespace is not a runtime capability or a proof that every child is used.


## Member-level witnesses and unresolved cases

The following witnesses include an explicit receiver type in the surrounding code. They supplement the syntactic scanner; they do not imply that all similarly named members were resolved.

| Member | Typed witness | Why this is the original type |
| --- | --- | --- |
| `metal::chrono::treaty::Clock::count_for` | [server/src/basis/room/fund/schedule.rs:38](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/schedule.rs#L38) | clock is obtained from LocalTiming::clock in this function. |
| `metal::chrono::treaty::Clock::deadline` | [server/src/cross/park/schedule.rs:67](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/park/schedule.rs#L67) | Sign::clock is declared as the original borrowed Chrono Clock. |
| `metal::chrono::treaty::MeterReceipt::occupancy` | [server/src/basis/room/fund/settlement.rs:40](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/settlement.rs#L40) | meter is the function parameter MeterReceipt<Occupancy>. |
| `metal::chrono::treaty::MeterReceipt::is_unused` | [server/src/basis/room/fund/settlement.rs:43](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/settlement.rs#L43) | meter is the function parameter MeterReceipt<Occupancy>. |
| `metal::chrono::treaty::MeterReceipt::evidence` | [server/src/basis/room/fund/settlement.rs:46](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/basis/room/fund/settlement.rs#L46) | meter is the function parameter MeterReceipt<Occupancy>. |
| `metal::interrupt::treaty::HardwareClaim::identity` | [server/src/units/communication/interrupt/delivery.rs:152](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/units/communication/interrupt/delivery.rs#L152) | claim is declared &impl HardwareClaim in InterruptSource::receive. |
| `metal::interrupt::treaty::RouteControl::enable_ready` | [server/src/units/communication/interrupt/programming.rs:375](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/units/communication/interrupt/programming.rs#L375) | route is declared &mut impl RouteControl in drive. |
| `metal::interrupt::treaty::StopTimer::clock` | [server/src/cross/participation/funded.rs:90](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/participation/funded.rs#L90) | timer is declared &mut dyn StopTimer<Failure = StopFailure>. |
| `metal::interrupt::treaty::AbsoluteTimer::confirmed_deadline` | [server/src/cross/participation/funded.rs:96](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/server/src/cross/participation/funded.rs#L96) | StopTimer extends AbsoluteTimer; timer is the same explicit dyn StopTimer parameter. |
| `metal::processor::Protection::is_outer` | [metal/src/processor/executor/local/resident/protection.rs:23](https://github.com/shuyra-arche/limen/blob/8576b512222f54c6ca37c1b21f3bd69a78d75430/metal/src/processor/executor/local/resident/protection.rs#L23) | machine is declared crate::processor::Protection<'static>; the treaty Protection is a separate wrapper. |

### Remaining decisions

1. `SupervisorRegisters::{comparison,set_comparison}` and the corresponding operation-table fields require a separate Sstc selection decision at this baseline. The replacement-line evidence does not cover the comparator. A later implementation must carry its own new baseline and tests.
2. Public runtime methods such as `LocalExecution` operations need receiver-type resolution before any visibility reduction. Their Server family is established, so an unresolved member is especially not a removal candidate.
3. Native entry/execution tables expose fields used by backend assembly and typed binding. Literal field-name search would lose ABI consumers; preserve those contracts until native uses are traced explicitly.
4. Host unavailable implementations share public aliases with native implementations. Their separate rows reflect distinct definitions, not additional native capability.
5. The source inventory includes tests, benches, Platform and independent Guest entrypoints. It does not inspect repositories outside this fixed source tree.

## Reproduce without rebuilding

Use the four rustdoc JSON inputs identified in the metadata. The extractor and reference scanner are shared with the other domain reports.

```sh
python3 docs/metal-audit/memory-extract.py /path/to/api-after /tmp/metal-api.json
python3 docs/metal-audit/references.py /tmp/metal-api.json --output /tmp/metal-references.json
python3 docs/metal-audit/processor-chrono-interrupt.py /tmp/metal-api.json /tmp/metal-references.json
```

No Cargo build or runtime test is part of this report generation.
