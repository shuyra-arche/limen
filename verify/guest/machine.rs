//! Defaults for the complete verification environment selected by the build.

use crate::platform::{
    Board, DEVICE_LIMIT, Firmware, Floating, Interrupt, Iommu, Platform, Serial, Setting, Vector,
};

impl Platform {
    pub const fn native(processors: u8) -> Self {
        #[cfg(limen_guest_environment = "riscv64-sbi-virt")]
        let (board, firmware, interrupt) = (Board::Virt, Firmware::OpenSbi, Interrupt::Plic);
        #[cfg(limen_guest_environment = "aarch64-uefi-virt")]
        let (board, firmware, interrupt) = (Board::Virt, Firmware::Aavmf, Interrupt::GicV3);
        #[cfg(limen_guest_environment = "x86_64-uefi-q35")]
        let (board, firmware, interrupt) = (Board::Q35, Firmware::Ovmf, Interrupt::Apic);
        Self {
            board,
            firmware,
            interrupt,
            processors,
            aclint: false,
            sstc: Setting::Default,
            floating: Floating::Default,
            vector: Vector::Default,
            iommu: Iommu::None,
            serial: Serial::Default,
            devices: [None; DEVICE_LIMIT],
        }
    }
}
