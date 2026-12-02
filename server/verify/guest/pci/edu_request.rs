//! One bounded PCI EDU command and a separate completion observation.
use limen_server::metal::memory::access::treaty::register::RegisterWindow;
const SOURCE: usize = 0x80;
const DESTINATION: usize = 0x88;
const COUNT: usize = 0x90;
const COMMAND: usize = 0x98;
const START: u32 = 1;
const WRITE_TO_RAM: u32 = 2;
const BUFFER: u32 = 0x4_0000;
pub const BYTES: u32 = 4;

pub enum Direction {
    FromRam,
    ToRam,
}

/// # Safety
/// Authorize the original buffer and retain this exact exclusively held EDU.
pub unsafe fn start(
    registers: &mut RegisterWindow<'_>,
    order: fn(),
    address: u32,
    direction: Direction,
) {
    let (source, destination, command) = match direction {
        Direction::FromRam => (address, BUFFER, START),
        Direction::ToRam => (BUFFER, address, START | WRITE_TO_RAM),
    };
    unsafe {
        assert_eq!(registers.read_u32(COMMAND).unwrap() & START, 0);
        registers.write_u32(SOURCE, source).unwrap();
        registers.write_u32(DESTINATION, destination).unwrap();
        registers.write_u32(COUNT, BYTES).unwrap();
        order();
        registers.write_u32(COMMAND, command).unwrap();
        order();
    }
}
pub fn drained(registers: &mut RegisterWindow<'_>, order: fn()) -> bool {
    let done = unsafe { registers.read_u32(COMMAND).unwrap() } & START == 0;
    order();
    done
}
