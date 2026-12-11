# Early exceptions

## Claiming the emergency stack

Processor Terminal reserves one 16 KiB stack for terminal diagnostics. Its atomic
pointer initially holds the first address past the stack, relocated with the
image. The stack is armed before RV64 clears BSS and before either UEFI image
installs its vectors. The aligned Rust stack object uses ordinary writable
image storage. On RV64 the initialized claim pointer lies outside BSS. An
exception during the clear abandons that clear on the sole major hart, while
other harts remain under firmware control. The reporter uses stack storage
without relying on its previous contents.

Each entry exchanges the pointer for null using registers. Only the CPU that
obtains a non-null top switches to it and enters Rust. A nested or concurrent
exception parks without touching the reporting CPU's stack. The terminal path
never returns the pointer. [Stack and reporting policy](../server/src/metal/processor/execution/terminal/trap.rs)

On AArch64 the Image selects the native terminal vectors and the fallback
entry used by the installed Runtime and the EL0 step. All three paths use
the same immutable reference to the original stack pointer.
[AArch64 terminal entry](../metal/aarch64/src/processor/terminal.rs)

## Capturing the interrupted context

| Backend | Before switching stacks | On the emergency stack |
| --- | --- | --- |
| RV64 | Take the terminal stack from its resident atomic slot and preserve the interrupted SP. | Read `scause`, `sepc`, `stval` and `sstatus`. |
| AArch64 | Preserve the vector slot and the entry value of `SP_EL1`. | Read `ELR_EL1`, select the interrupted SP from the slot and interpret ESR and FAR when applicable. |
| x86_64 | Normalize the hardware error-code slot and preserve the frame address. | Decode the vector, error code, RIP and interrupted RSP. Read CR2 for a page fault. |

Before a runtime IDT is installed on x86, the CPU pushes the early interrupt
frame on the interrupted stack. All three backends deliver cause, PC, value,
interrupted SP and native status to the reporter.

## Runtime interrupt capture

All three native runtime entries deliver the same non-copyable, processor-local
`Interrupt<'frame>` through a single Hook binding. The selected native
representation retains the original frame for the handler's lifetime. RV64
keeps its actual supervisor cause and separately configured admitted sources;
AArch64 keeps the original EL1 frame; x86_64 keeps the installed vector and
runtime relation. Native receiver operations still establish the actual
reception and completion. A captured source alone does not grant a stop or
return request. RV64 Timer issues a single TimerReceipt owning the original
capture only after verifying the due comparison, pending cause, and masked
line. The Processor independently consumes this evidence to authorize a
native return change after the original occupancy and stop checks. Dropping
the receipt leaves any unfinished comparator clearing with Timer; reception
is neither complete hardware clearing nor evidence of actual Unit departure.

The AArch64 Backend saves and restores the original EL1 frame, including
the admitted FP/SIMD, SVE and SME state. Server dispatch borrows that frame
on the installed IRQ stack and determines whether to return to it or
retain it while returning to the original dispatcher.

## x86_64 runtime entry

A trusted CPL0 Executor can install permanent descriptor tables with
independent IST stacks for the selected IRQ, NMI, double fault and terminal
fallback. The admitted source GDT stays resident for later SIPI startup.
The runtime GDT preserves its selectors while the old IDT is still active.
The new IDT is installed after the new TSS and its selectors are read back.

The selected external interrupt uses a non-nested base x87/SSE profile.
The entry owns the machine frame through `IRETQ`. The Local APIC separately
checks the captured processor, vector and original in-service receipt before
acknowledging the interrupt. The IRQ stack excludes ordinary synchronization.
Terminal entries use their own hardware stacks and require no ordinary local
lookup.
[Runtime and stack ownership](../server/src/metal/processor/execution/runtime/x86_64/mod.rs)

## Failure shutdown

The reporter attempts diagnostic output and requests failure shutdown even if
the writer refuses a byte. It parks the CPU if reset is unavailable or returns.
UEFI images supply immutable callbacks valid after Boot Services exit. An RV64
early trap probes SBI directly because it can precede normal service publication.
[Terminal](../server/src/metal/processor/execution/terminal/mod.rs)
