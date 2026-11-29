//! Value interpretation shared by x86 entry and machine consumers.

pub const fn kernel_selector(cs: u16) -> bool {
    cs & 3 == 0
}

pub const fn interrupts_masked(rflags: usize) -> bool {
    const IF: usize = 1 << 9;
    rflags & IF == 0
}

pub const fn paging(cr0: usize) -> bool {
    const PG: usize = 1 << 31;
    cr0 & PG != 0
}

/// Supplied CR0, CR4 and CPUID.1.ECX's OSXSAVE state report.
/// Feature presence belongs to the ISA description, not these controls.
#[derive(Clone, Copy)]
pub struct FloatingControl {
    cr0: usize,
    cr4: usize,
    ecx: u32,
}

impl FloatingControl {
    pub const fn from_registers(cr0: usize, cr4: usize, ecx: u32) -> Self {
        Self { cr0, cr4, ecx }
    }

    pub const fn emulation(self) -> bool {
        self.cr0 & (1 << 2) != 0
    }

    pub const fn switched(self) -> bool {
        self.cr0 & (1 << 3) != 0
    }

    pub const fn os_fxsave(self) -> bool {
        self.cr4 & (1 << 9) != 0
    }

    pub const fn os_xsave(self) -> bool {
        self.cr4 & (1 << 18) != 0
    }

    pub const fn reported_xsave(self) -> bool {
        self.ecx & (1 << 27) != 0
    }
}
