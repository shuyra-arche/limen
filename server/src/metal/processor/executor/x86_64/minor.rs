//! Legacy xAPIC startup. The loader reserves one executable SIPI page
//! below 1 MiB. Its contents and the BSP's identity mappings stay resident.
use crate::metal::processor::{
    description::x86_64::descriptor::Descriptor,
    executor::{
        local,
        startup::minor::{self as launch, Minor, StartError},
        x86_64::entry as machine,
    },
};
use crate::metal::{
    interrupt::x86_64::internal::apic::{Failure, LocalApic},
    memory::mmu::internal::x86_64::context::Controls,
    processor::execution::x86_64::terminal,
};
use core::{arch::naked_asm, mem::offset_of, ptr, sync::atomic::Ordering};
use limen_treaty::model::PhysicalAddress;

/// The original GDT and selector observed before any Runtime replacement.
/// The trusted startup owner keeps the original mapping live for later SIPIs.
#[derive(Clone, Copy)]
pub(super) struct Launch {
    gdt: Descriptor,
    code: u16,
}

impl Launch {
    pub(super) fn observe() -> Self {
        Self {
            gdt: machine::current_gdt(),
            code: machine::current_code(),
        }
    }
}

pub type DeliveryError = isize;

pub(in crate::metal::processor::executor) struct MinorContext;
pub(in crate::metal::processor::executor) const fn minor_context() -> MinorContext {
    MinorContext
}

/// The caller owns the low executable page and a timer valid after firmware exit.
/// The delay takes microseconds and reports whether the full interval elapsed.
pub enum Startup {
    Xapic {
        controller: LocalApic<'static>,
        trampoline: core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>,
        delay: fn(u32) -> bool,
    },
}
const CODE: usize = 128;
const PARAMS: usize = CODE;
#[repr(C, packed)]
struct Parameters {
    gdt_limit: u16,
    gdt_base: u32,
    cr4: u32,
    cr3: u32,
    efer: u32,
    cr0: u32,
    slot: u32,
    destination: u32,
    selector: u16,
}
const _: () = assert!(PARAMS + size_of::<Parameters>() <= 4096);

fn failure(error: Failure) -> StartError {
    match error {
        Failure::Scope => StartError::Rejected(-2),
        Failure::Busy => StartError::Rejected(-1),
        Failure::Unconfirmed => StartError::Unconfirmed(-1),
    }
}

pub(in crate::metal::processor::executor) unsafe fn wake_minor(
    slot: &Minor,
    processor: usize,
    method: &mut Startup,
) -> Result<(), StartError> {
    let Startup::Xapic {
        controller,
        trampoline,
        delay,
    } = method;
    let page = PhysicalAddress::new(trampoline.addr().get() as u64);
    // Reject conflicting or uncertain old ICR effects before rewriting
    // the original trampoline.
    let prepared = controller.prepare(processor, page).map_err(failure)?;
    let controls = unsafe { Controls::current() };
    let storage = local::ordinary_storage().ok_or(StartError::Rejected(-2))?;
    let original = storage.launch().ok_or(StartError::Rejected(-2))?;
    let (gdt, cs) = (original.gdt, original.code);
    let low = |v: usize| u32::try_from(v).map_err(|_| StartError::Rejected(-2));
    // The reset stub uses a 32-bit far pointer and four-level identity mappings.
    if !controls.four_level_untagged() {
        return Err(StartError::Rejected(-2));
    }
    let params = Parameters {
        gdt_limit: gdt.limit,
        gdt_base: low(gdt.base)?,
        // Preserve PAE, PGE, OSFXSR and OSXMMEXCPT for the first Rust frame.
        cr4: (controls.cr4 as u32) & 0x6a0,
        cr3: low(controls.cr3)?,
        efer: (controls.efer as u32 & (1 << 11)) | (1 << 8),
        cr0: controls.cr0 as u32,
        slot: low(ptr::from_ref(slot).expose_provenance())?,
        destination: low(minor as *const () as usize)?,
        selector: cs,
    };
    let target = trampoline.cast::<u8>().as_ptr();
    unsafe {
        ptr::copy_nonoverlapping(reset_stub as *const u8, target, CODE);
        target
            .add(PARAMS)
            .cast::<Parameters>()
            .write_unaligned(params);
    }
    core::sync::atomic::fence(Ordering::SeqCst);
    slot.publish();
    // The original caller keeps the trampoline and qualified APIC alive.
    // Identity mapping of the trampoline is this boot profile's premise.
    unsafe { prepared.start(*delay) }.map_err(failure)
}

// Position-independent reset code: DS addresses the SIPI page. The two
// explicitly encoded far operands use a 16-bit address and a 32-bit base/IP.
#[unsafe(naked)]
unsafe extern "C" fn reset_stub() -> ! {
    naked_asm!(
        ".code16",
        "2: cli",
        "cld",
        "mov ax,cs",
        "mov ds,ax",
        ".byte 0x66,0x0f,0x01,0x16",
        ".short {gdt}", // lgdt32 [disp16]
        "mov eax,dword ptr [{cr4}]",
        "mov cr4,eax",
        "mov eax,dword ptr [{cr3}]",
        "mov cr3,eax",
        "mov ecx,0xc0000080",
        "mov eax,dword ptr [{efer}]",
        "xor edx,edx",
        "wrmsr",
        "mov esi,dword ptr [{slot}]",
        "mov eax,dword ptr [{cr0}]",
        "mov cr0,eax",
        ".byte 0x66,0xff,0x2e",
        ".short {dest}", // jmp far m16:32
        ".fill {size} - (. - 2b),1,0x90",
        ".code64",
        gdt = const PARAMS,
        cr4 = const PARAMS+offset_of!(Parameters,cr4),
        cr3 = const PARAMS+offset_of!(Parameters,cr3),
        efer = const PARAMS+offset_of!(Parameters,efer),
        slot = const PARAMS+offset_of!(Parameters,slot),
        cr0 = const PARAMS+offset_of!(Parameters,cr0),
        dest = const PARAMS+offset_of!(Parameters,destination),
        size = const CODE,
    )
}

#[unsafe(naked)]
unsafe extern "sysv64" fn minor() -> ! {
    naked_asm!(
        "mov esi,esi",
        "mov eax,1",
        "cpuid",
        "shr ebx,{identity_shift}",
        "mov edi,ebx",
        "cmp dword ptr [rsi+{state}],{published}",
        "jne 2f",
        "cmp rdi,[rsi+{processor}]",
        "jne 2f",
        "mov eax,{published}",
        "mov ecx,{entered}",
        "lock cmpxchg [rsi+{state}],ecx",
        "jne 2f",
        "mov rsp,[rsi+{stack}]",
        "call {finish}",
        "2: cli",
        "hlt",
        "jmp 2b",
        identity_shift = const crate::metal::processor::description::x86_64::cpu::INITIAL_APIC_SHIFT,
        processor = const launch::PROCESSOR_OFFSET,
        state = const launch::STATE_OFFSET,
        stack = const launch::STACK_OFFSET,
        published = const launch::PUBLISHED,
        entered = const launch::ENTERED,
        finish = sym finish,
    )
}
unsafe extern "sysv64" fn finish(processor: usize, slot: &'static Minor) -> ! {
    unsafe { super::local::clear_local() };
    // The major CPU has already published the complete, immutable diagnostic IDT.
    terminal::load_idt();
    assert!(super::entry::matches_identity(processor));
    launch::arrive(processor, slot)
}
