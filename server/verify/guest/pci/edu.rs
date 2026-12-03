//! EDU register and completion protocol shared by the PCI board fixtures.

use limen_server::metal::memory::access::treaty::register::RegisterWindow;

#[path = "edu_request.rs"]
mod request;
use request::BYTES;
pub(super) use request::Direction;

pub(crate) struct Edu {
    registers: RegisterWindow<'static>,
    order: fn(),
    now: fn() -> u64,
    timeout: u64,
    mask: u32,
}

impl Edu {
    pub(super) fn admit(
        mut registers: RegisterWindow<'static>,
        order: fn(),
        now: fn() -> u64,
        hertz: u64,
        mask: u32,
    ) -> Self {
        assert_eq!(unsafe { registers.read_u32(0) }.unwrap() & 0xffff, 0xed);
        Self {
            registers,
            order,
            now,
            timeout: hertz.checked_mul(2).filter(|ticks| *ticks != 0).unwrap(),
            mask,
        }
    }

    /// The admitted board fixture retains the source/destination resources
    /// and excludes competing CPU/device accesses until completion.
    pub(super) unsafe fn transfer(&mut self, address: u32, direction: Direction) {
        assert!(address <= self.mask - (BYTES - 1));
        unsafe {
            request::start(&mut self.registers, self.order, address, direction);
            let start = (self.now)();
            while !request::drained(&mut self.registers, self.order) {
                assert!(
                    (self.now)().wrapping_sub(start) < self.timeout,
                    "EDU timeout"
                );
                core::hint::spin_loop();
            }
            (self.order)();
        }
    }
}

mod dma {
    use super::{BYTES, Direction as EduDirection, Edu, request};
    use limen_server::metal::memory::access::treaty::command::{CommandControl, Direction};
    use limen_treaty::model::{ByteLength, ExternalAddress};

    // A single bounded EDU command. The QEMU timer completes its PCI memory
    // operation before clearing START. The fixture excludes other issuers.
    unsafe impl CommandControl for Edu {
        fn supports(&self, start: ExternalAddress, bytes: ByteLength, _: Direction) -> bool {
            bytes.get() == u64::from(BYTES) && start.get() <= u64::from(self.mask - (BYTES - 1))
        }

        unsafe fn submit(
            &mut self,
            start: ExternalAddress,
            bytes: ByteLength,
            direction: Direction,
        ) -> bool {
            if !self.supports(start, bytes, direction) {
                return false;
            }
            let direction = match direction {
                Direction::WriteMemory => EduDirection::ToRam,
                Direction::ReadMemory => EduDirection::FromRam,
            };
            unsafe {
                request::start(
                    &mut self.registers,
                    self.order,
                    start.get() as u32,
                    direction,
                )
            };
            true
        }

        fn drained(&mut self) -> bool {
            request::drained(&mut self.registers, self.order)
        }
    }
}
