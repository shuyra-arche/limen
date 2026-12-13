//! RISC-V interrupt-controller bindings to the original physical CPUs.

use metal::{
    description::treaty::devicetree::{DeviceTree, Error},
    processor::description::riscv64::cpu::RiscvCpus,
};

const TARGET_LIMIT: usize = 256;

/// Resolve an actual CPU interrupt-controller phandle in the original tree.
/// A physical Hart ID is not a controller's dense target index.
pub fn target_hart<'a>(
    tree: &DeviceTree<'a>,
    cpus: &RiscvCpus<'a>,
    handle: u32,
) -> Result<u64, Error> {
    let node = tree.phandle(handle)?.ok_or(Error::Missing)?;
    if !node.compatible(b"riscv,cpu-intc")?
        || node.property(b"interrupt-controller")? != Some(b"")
        || node.property(b"#interrupt-cells")? != Some(&1u32.to_be_bytes())
    {
        return Err(Error::Unsupported);
    }
    let parent = node.parent()?.ok_or(Error::Missing)?;
    cpus.identify(&parent).ok_or(Error::Format)
}

/// Check the complete homogeneous interrupts-extended list. Indexes follow
/// controller wiring, not the physical Hart numbers.
pub fn target_index<'a>(
    tree: &DeviceTree<'a>,
    cpus: &RiscvCpus<'a>,
    bytes: &[u8],
    cause: u32,
    hart: u64,
) -> Result<Option<(usize, usize)>, Error> {
    let (pairs, remainder) = bytes.as_chunks::<8>();
    let count = pairs.len();
    if count == 0 || !remainder.is_empty() {
        return Err(Error::Format);
    }
    if count > TARGET_LIMIT {
        return Err(Error::Capacity);
    }
    let mut seen = [0; TARGET_LIMIT];
    let mut target = None;
    for (index, pair) in pairs.iter().enumerate() {
        let handle = u32::from_be_bytes(pair[..4].try_into().unwrap());
        let kind = u32::from_be_bytes(pair[4..].try_into().unwrap());
        if kind != cause {
            return Err(Error::Unsupported);
        }
        let id = target_hart(tree, cpus, handle)?;
        if seen[..index].contains(&id) {
            return Err(Error::Conflict);
        }
        seen[index] = id;
        if id == hart {
            target = Some((index, count));
        }
    }
    Ok(target)
}

use metal::interrupt::treaty::reception::supervisor::Cause;

const fn code(cause: Cause) -> usize {
    match cause {
        Cause::Software => 1,
        Cause::Timer => 5,
        Cause::External => 9,
    }
}

/// SIE and SIP use the same bit assignments as the corresponding trap codes.
pub const fn mask(cause: Cause) -> usize {
    1 << code(cause)
}

/// Reject synchronous exceptions and interrupts outside the supervisor set.
pub fn decode(raw: usize) -> Option<Cause> {
    const INTERRUPT: usize = 1 << (usize::BITS - 1);
    [Cause::Software, Cause::Timer, Cause::External]
        .into_iter()
        .find(|&cause| raw == INTERRUPT | code(cause))
}
