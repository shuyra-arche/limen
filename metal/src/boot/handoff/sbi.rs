//! Trusted SBI boot input and service installation.

#[cfg(limen_handoff = "sbi")]
use super::identity_extent;
#[cfg(limen_handoff = "sbi")]
use super::{Descriptions, Facts};
use crate::description::devicetree::{ALIGNMENT, HEADER_SIZE, MAX_BLOCK_BYTES, header_layout};
use crate::description::treaty::devicetree::{
    DeviceTree, Error,
    memory::{self, DtbMemory},
};
#[cfg(limen_handoff = "sbi")]
use crate::processor::treaty::Terminal;
#[cfg(limen_handoff = "sbi")]
use crate::{
    boot::image::elf, firmware::treaty::sbi::platform_services,
    processor::description::riscv64::cpu::RiscvCpus,
};
use core::{ops::Range, slice};

#[cfg(limen_handoff = "sbi")]
fn write_byte(byte: u8) -> bool {
    unsafe { (crate::boot::treaty::sbi_transport().write_byte)(byte) }
}

#[cfg(limen_handoff = "sbi")]
fn reset(success: bool) {
    unsafe { (crate::boot::treaty::sbi_transport().reset)(success) }
}

#[cfg(limen_handoff = "sbi")]
static TERMINAL: Terminal = Terminal::new(Some(write_byte), Some(reset));

// SBI can supply terminal operations even before the image initializes BSS.
// Probe the real firmware on this path; do not read a published terminal.
#[cfg(limen_handoff = "sbi")]
fn probe_terminal() -> (Terminal, bool) {
    let available = unsafe { (crate::boot::treaty::sbi_transport().extensions)() };
    (
        Terminal::new(
            available.console.then_some(write_byte),
            available.reset.then_some(reset),
        ),
        available.console && available.reset,
    )
}

#[cfg(limen_handoff = "sbi")]
pub(crate) fn terminal_for_trap() -> Terminal {
    probe_terminal().0
}

#[cfg(limen_handoff = "sbi")]
pub(crate) fn terminal_on_entry() -> Terminal {
    let (terminal, complete) = probe_terminal();
    if !complete {
        terminal.reject(format_args!(
            "FAIL Limen boot: required SBI debug console or system reset unavailable\n"
        ));
    }
    TERMINAL.install_early();
    TERMINAL
}

#[cfg(limen_handoff = "sbi")]
pub(crate) unsafe fn admit<'a>(
    hart: usize,
    input: *const (),
    descriptions: &mut Descriptions<'a>,
) -> Option<Facts<'a>> {
    // The actual linked image provides the original readable window,
    // independently of the firmware's pointer and the DTB contents.
    let window = elf::dtb_window();
    let image = elf::extent();
    let parsed = unsafe { read(input, window, image.clone(), &mut descriptions.memory) };
    let tree = match parsed {
        Ok(tree) => tree,
        Err(error) => Terminal::early().reject(format_args!("FAIL Limen boot: DTB {error:?}\n")),
    };
    let cpus = match RiscvCpus::read(&tree) {
        Ok(Some(cpus)) => cpus,
        Ok(None) => Terminal::early().reject(format_args!("FAIL Limen boot: missing CPU scope\n")),
        Err(error) => {
            Terminal::early().reject(format_args!("FAIL Limen boot: DTB CPU {error:?}\n"))
        }
    };
    if !cpus.cpu(hart as u64).is_some_and(|cpu| cpu.enabled()) {
        Terminal::early().reject(format_args!(
            "FAIL Limen boot: firmware Hart missing or disabled in DTB\n"
        ));
    }
    // The entry ABI supplies the current Hart identity in a0. HSM can also
    // report the state of that named Hart when the extension is available.
    let sbi = platform_services().unwrap_or_else(|error| {
        Terminal::early().reject(format_args!("FAIL Limen boot: SBI BASE {error:?}\n"))
    });
    let hsm = sbi.hart_state_management().unwrap_or_else(|error| {
        Terminal::early().reject(format_args!("FAIL Limen boot: SBI HSM probe {error:?}\n"))
    });
    if hsm.is_some_and(|service| !service.started(hart)) {
        Terminal::early().reject(format_args!("FAIL Limen boot: SBI Hart status mismatch\n"));
    }
    descriptions.cpus = Some(cpus);
    descriptions.sbi = Some(sbi);
    descriptions.device_tree = Some(tree);
    let bytes = tree.bytes().as_ptr_range();
    descriptions.device_tree_physical =
        Some(unsafe { identity_extent(bytes.start.addr()..bytes.end.addr()) }?);
    let image = unsafe { identity_extent(image) }?;
    Some(Facts {
        image,
        firmware_map: None,
        map_storage: None,
    })
}

/// # Safety
///
/// The trusted firmware must supply immutable readable storage for the header
/// at a nonzero aligned address. This check reads only the fixed-size header.
unsafe fn extent(header: *const [u32; 10], image: Range<usize>) -> Option<Range<usize>> {
    let address = header.addr();
    let header_end = address.checked_add(HEADER_SIZE)?;
    if header.is_null()
        || !address.is_multiple_of(ALIGNMENT)
        || overlaps_extent(&(address..header_end), &image)
    {
        return None;
    }

    let header = header_layout(unsafe { header.read_volatile() }.map(u32::from_be))?;
    let extent = address..address.checked_add(header.size as usize)?;
    (!overlaps_extent(&extent, &image)).then_some(extent)
}

fn overlaps_extent(first: &Range<usize>, second: &Range<usize>) -> bool {
    !first.is_empty() && !second.is_empty() && first.start < second.end && second.start < first.end
}

/// # Safety
///
/// The trusted platform provides a readable equal-address window and
/// guarantees that the firmware's initialized DTB storage remains readable
/// and immutable for the returned view's lifetime. The DTB cannot supply any
/// part of that window bound.
pub unsafe fn read<'a>(
    input: *const (),
    window: Range<usize>,
    image: Range<usize>,
    memory: &mut Option<DtbMemory>,
) -> Result<DeviceTree<'a>, Error> {
    *memory = None;
    let start = input.addr();
    let header_end = start.checked_add(HEADER_SIZE).ok_or(Error::Window)?;
    if !window.contains(&start) || header_end > window.end {
        return Err(Error::Window);
    }
    let range = unsafe { extent(input.cast(), image) }.ok_or(Error::Format)?;
    if range.end > window.end {
        return Err(Error::Window);
    }
    if range.len() > MAX_BLOCK_BYTES {
        return Err(Error::Capacity);
    }
    // Only the exact DTB is borrowed. The enclosing window can contain
    // unrelated allocations, firmware storage and uninitialized bytes.
    let blob = unsafe { slice::from_raw_parts(input.cast(), range.len()) };
    let tree = DeviceTree::new(blob)?;
    memory::describe(tree, memory)?;
    Ok(tree)
}

#[cfg(test)]
#[path = "../../../tests/platform/handoff/sbi.rs"]
mod tests;
