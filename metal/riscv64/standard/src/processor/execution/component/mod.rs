//! Real floating and vector register groups, independent of integer Saved.

mod floating;
mod segment;

use metal::processor::execution::riscv64::{FS_MASK, VS_MASK};
pub(super) mod layout;
use layout::Initialize;
pub use layout::{Body, Install, Pause, Preservation, Preserve};

use metal::processor::{
    description::riscv64::{
        cpu::RiscvCpus,
        isa::{RiscvExtension, RiscvIsa},
    },
    treaty::{ProcessorId, try_current_processor},
};

fn integer() -> bool {
    use metal::processor::description::riscv64::status::Status;
    super::profile::integer(Status::from_bits(crate::processor::startup::status()))
}

pub use floating::Floating;
pub(super) use segment::suspend;
pub use segment::{Image, Segment};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Group {
    Floating,
    Vector,
}

impl Group {
    const fn mask(self) -> usize {
        match self {
            Self::Floating => FS_MASK,
            Self::Vector => VS_MASK,
        }
    }
}

/// The native save layout and operations, not a Unit admission. The
/// word count includes all control fields.
pub struct Component {
    group: Group,
    processor: ProcessorId,
    words: usize,
    initialize: Initialize,
    install: Install,
    preserve: Preserve,
}

impl Component {
    pub const fn words(&self) -> usize {
        self.words
    }

    /// The assembly entry expects (material, exact word count).
    /// It accepts only a masked context with the component Off. It installs
    /// the complete trusted initial/saved snapshot and marks it Clean.
    /// A zero result rejects installation. A nonzero result establishes the
    /// hardware value, not any Room admission or occupancy.
    pub const fn install(&self) -> Install {
        self.install
    }

    /// The assembly entry expects the same installed snapshot material and
    /// word count. A Clean observation may retain it; Dirty writes the full
    /// state. Success disables only this component. Unknown/Off/Initial or
    /// incompatible material is rejected without consuming the original value.
    pub const fn preserve(&self) -> Preserve {
        self.preserve
    }
}

fn described<'a>(cpus: &RiscvCpus<'a>) -> Option<(ProcessorId, RiscvIsa<'a>)> {
    if !integer() {
        return None;
    }
    let id = try_current_processor()?;
    let cpu = cpus.cpu(id.get() as u64)?;
    if !cpu.enabled() {
        return None;
    }
    Some((id, RiscvIsa::describe(&cpu).ok().flatten()?))
}

impl Component {
    /// Select the full actual floating register width. D and F share the
    /// register file; never use the single-width image on a D-capable Hart.
    /// # Safety
    /// The CPU scope is the trusted, actual hardware description for this
    /// local processor; the selected native extension and CSR access are
    /// implemented and permitted by the machine. The assembly caller must
    /// maintain this qualification through every operation.
    pub unsafe fn floating(cpus: &RiscvCpus<'_>) -> Option<(Floating, Self)> {
        let (processor, isa) = described(cpus)?;
        if !isa.has(RiscvExtension::Float) || isa.has(RiscvExtension::Quad) {
            return None;
        }
        let shape = if isa.has(RiscvExtension::Double) {
            Floating::Double
        } else {
            Floating::Single
        };
        Some((shape, shape.component(processor)))
    }

    /// Measure the actual VLENB with VS enabled only for the CSR probe.
    /// # Safety
    /// The supplied CPU scope is the actual trusted hardware description,
    /// including full V; no live vector state belongs to another owner.
    /// Local ordinary execution is masked and must remain so. The future
    /// native caller must preserve the actual VLEN/ELEN compatibility and
    /// exclude intervening component accesses or control changes.
    pub unsafe fn vector(cpus: &RiscvCpus<'_>) -> Option<Self> {
        let (processor, isa) = described(cpus)?;
        if !isa.has(RiscvExtension::Vector)
            || !isa.has(RiscvExtension::Float)
            || !isa.has(RiscvExtension::Double)
        {
            return None;
        }
        let bytes = unsafe { super::vector::vlenb() };
        if !(16..=8192).contains(&bytes) || !bytes.is_power_of_two() {
            return None;
        }
        let registers = super::vector::REGISTERS;
        Some(Self {
            group: Group::Vector,
            processor,
            // vl, vtype, vstart, vcsr, then all 32 registers.
            words: 4 + 4 * bytes,
            initialize: registers.initialize,
            install: registers.install,
            preserve: registers.preserve,
        })
    }
}
