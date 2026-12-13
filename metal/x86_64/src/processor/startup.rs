//! Native UEFI stack transfer and the xAPIC SIPI reset entry.

use core::{
    arch::{asm, naked_asm, x86_64::__cpuid_count},
    mem::offset_of,
    ptr,
};
use metal::processor::entry::x86_64::{
    Descriptor, INITIAL_APIC_SHIFT, Major, MajorArrival, MinorLayout, PrepareReset,
    ResetParameters, Startup, StartupSet, Vector,
};

use metal::processor::description::x86_64::cpu::{
    Error, ExtendedIdentity, IdentitySource, TopologyLeaf, legacy_apic_id,
};

unsafe extern "Rust" {
    pub(super) static LIMEN_X86_STARTUP: StartupSet;
}

fn cpuid(leaf: u32) -> [u32; 4] {
    let registers = __cpuid_count(leaf, 0);
    [registers.eax, registers.ebx, registers.ecx, registers.edx]
}

fn topology(leaf: TopologyLeaf) -> Result<Option<ExtendedIdentity>, Error> {
    ExtendedIdentity::describe(IdentitySource::Topology {
        leaf,
        registers: cpuid(leaf as u32),
    })
}

fn extended_identity(basic: [u32; 4]) -> Result<Option<ExtendedIdentity>, Error> {
    let [maximum, ebx, ecx, edx] = basic;
    let vendor = [ebx, edx, ecx];
    let amd = vendor == [0x6874_7541, 0x6974_6e65, 0x444d_4163]
        || vendor == [0x6f67_7948, 0x6e65_476e, 0x656e_6975];
    let extended = if amd { cpuid(0x8000_0000)[0] } else { 0 };

    if extended >= TopologyLeaf::Amd as u32
        && let Some(identity) = topology(TopologyLeaf::Amd)?
    {
        return Ok(Some(identity));
    }
    for leaf in [TopologyLeaf::VersionTwo, TopologyLeaf::Extended] {
        if maximum >= leaf as u32
            && let Some(identity) = topology(leaf)?
        {
            return Ok(Some(identity));
        }
    }
    if extended >= 0x8000_001e && cpuid(0x8000_0001)[2] & (1 << 22) != 0 {
        return ExtendedIdentity::describe(IdentitySource::AmdExtended(cpuid(0x8000_001e)));
    }
    Ok(None)
}

pub struct LongModeStartup;

unsafe impl<L: MinorLayout> Startup<L> for LongModeStartup {
    const MAJOR: Major = enter_major;
    const MINOR: Vector = minor::<L>;
    const PREPARE_RESET: PrepareReset = prepare_reset;

    fn code() -> u16 {
        let code;
        unsafe { asm!("mov {:x}, cs", out(reg) code, options(nostack, nomem, preserves_flags)) };
        code
    }

    fn gdt() -> Descriptor {
        let mut descriptor = Descriptor { limit: 0, base: 0 };
        unsafe { asm!("sgdt [{}]", in(reg) &mut descriptor, options(nostack, preserves_flags)) };
        descriptor
    }

    fn idt() -> Descriptor {
        let mut descriptor = Descriptor { limit: 0, base: 0 };
        unsafe { asm!("sidt [{}]", in(reg) &mut descriptor, options(nostack, preserves_flags)) };
        descriptor
    }

    /// The installed legacy entry cannot claim a truncated full-width identity.
    fn matches_identity(processor: usize) -> bool {
        let basic = cpuid(0);
        if basic[0] < 1 {
            return false;
        }
        let initial = cpuid(1)[1];
        extended_identity(basic)
            .ok()
            .and_then(|extended| legacy_apic_id(initial, extended))
            .is_some_and(|identity| usize::from(identity) == processor)
    }

    unsafe fn flags_and_cr0() -> (usize, usize) {
        let (flags, cr0);
        unsafe { asm!("pushfq", "pop {}", "mov {}, cr0", out(reg) flags, out(reg) cr0) };
        (flags, cr0)
    }
}

/// Enter the original continuation on the supplied major stack.
///
/// # Safety
/// Call on the major CPU after ExitBootServices. The image, original GDT,
/// mappings and inputs must remain live. The supplied aligned stack and the
/// SysV arrival must be valid for the uninterrupted transition.
#[unsafe(naked)]
pub unsafe extern "sysv64" fn enter_major(
    _processor: usize,
    _input: *const (),
    _stack_top: usize,
    _material: *const (),
    _arrive: MajorArrival,
) -> ! {
    naked_asm!(
        "mov ax, cs",
        "test al, 3",
        "jnz 3f",
        "cli",
        "mov rax, cr0",
        "bt rax, 31",
        "jnc 2f",
        "cld",
        "mov rsp, rdx",
        "call r8",
        "2: hlt",
        "jmp 2b",
        "3: pause",
        "jmp 3b",
    );
}

const CODE: usize = 128;
const _: () = assert!(CODE + size_of::<ResetParameters>() <= 4096);

// The caller owns the writable identity-mapped SIPI page. The native reset
// bytes precede the original packed operands and contain no relocations.
unsafe fn prepare_reset(target: *mut u8, parameters: ResetParameters) {
    unsafe {
        ptr::copy_nonoverlapping(reset_stub as *const u8, target, CODE);
        target
            .add(CODE)
            .cast::<ResetParameters>()
            .write_unaligned(parameters);
    }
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
        gdt = const CODE,
        cr4 = const CODE+offset_of!(ResetParameters,cr4),
        cr3 = const CODE+offset_of!(ResetParameters,cr3),
        efer = const CODE+offset_of!(ResetParameters,efer),
        slot = const CODE+offset_of!(ResetParameters,slot),
        cr0 = const CODE+offset_of!(ResetParameters,cr0),
        dest = const CODE+offset_of!(ResetParameters,destination),
        size = const CODE,
    )
}

#[unsafe(naked)]
unsafe extern "sysv64" fn minor<L: MinorLayout>() -> ! {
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
        // The identity SIPI bridge is no longer executed. Switch before
        // the first stack access, keeping the published descriptor live.
        "mov rcx,[rsi+{root}]",
        "test rcx,rcx",
        "jz 3f",
        "mov cr3,rcx",
        "mov rax,cr3",
        "cmp rax,rcx",
        "jne 2f",
        "3: mov rsp,[rsi+{stack}]",
        "call [rip + {startup} + {arrive}]",
        "2: cli",
        "hlt",
        "jmp 2b",
        identity_shift = const INITIAL_APIC_SHIFT,
        processor = const L::PROCESSOR,
        state = const L::STATE,
        stack = const L::STACK,
        root = const L::ROOT,
        published = const L::PUBLISHED,
        entered = const L::ENTERED,
        startup = sym LIMEN_X86_STARTUP,
        arrive = const StartupSet::ARRIVE,
    )
}
