//! Compose verified major entry, retained firmware facts and original boot resources.
use crate::metal::{
    platform::{
        boot::treaty::{self, MajorMaterial},
        handoff::{self, Descriptions, Facts, identity_extent},
    },
    processor::{
        execution::terminal::trap,
        executor::startup::{entry, major},
        treaty::{ProcessorId, Terminal},
    },
};
use core::ops::Range;
use limen_treaty::model::PhysicalRange;

#[cfg(target_arch = "riscv64")]
use crate::metal::interrupt::treaty::Supervisor;

/// Original firmware facts alongside the hardware use admitted by Metal.
pub(crate) struct Admission<'a> {
    pub(crate) processor: ProcessorId,
    pub(crate) terminal: Terminal,
    pub(crate) stack: Range<usize>,
    pub(crate) facts: Facts<'a>,
    pub(crate) descriptions: &'a Descriptions<'a>,
    physical_stacks: [PhysicalRange; 2],
    #[cfg(limen_cooperative)]
    pub(crate) major: crate::metal::processor::treaty::Major,
    #[cfg(target_arch = "riscv64")]
    pub(crate) reception: Supervisor,
}

impl Admission<'_> {
    pub(crate) fn physical_stacks(&self) -> [PhysicalRange; 2] {
        self.physical_stacks
    }
}

/// # Safety
/// Run once on the major CPU after establishing its stack and exception entry.
/// The selected firmware ABI must retain its readable inputs and preserve the
/// trusted identity map for the resident image, entry stacks and buffers.
pub(in crate::metal) unsafe extern "C" fn start(
    processor: usize,
    input: *const (),
    stack_top: usize,
    material: &'static MajorMaterial,
) -> ! {
    let terminal = handoff::selected::terminal_on_entry();
    let stack = material.stack.range();
    if !major::verify(stack.clone(), stack_top) {
        terminal.reject(format_args!(
            "FAIL Limen boot: invalid CPU or firmware handoff\n"
        ));
    }

    #[cfg(limen_image = "elf")]
    if crate::metal::platform::image::elf::major_stack() != stack {
        terminal.reject(format_args!(
            "FAIL Limen boot: invalid linked stack bounds\n"
        ));
    }

    let Some((facts, descriptions)) = material
        .descriptions
        .retain(|descriptions| unsafe { handoff::selected::admit(processor, input, descriptions) })
    else {
        terminal.reject(format_args!(
            "FAIL Limen boot: invalid or repeated firmware input\n"
        ));
    };
    let physical_stacks = [stack.clone(), trap::stack_range()].map(|range| {
        unsafe { identity_extent(range) }
            .filter(|physical| facts.image.covers(*physical))
            .unwrap_or_else(|| {
                terminal.reject(format_args!(
                    "FAIL Limen boot: stacks outside physical image\n"
                ))
            })
    });
    if !unsafe { identity_extent(material.descriptions.range()) }.is_some_and(|physical| {
        facts.image.covers(physical)
            && physical_stacks
                .iter()
                .all(|stack| !stack.overlaps(physical))
    }) {
        terminal.reject(format_args!(
            "FAIL Limen boot: descriptions outside resident storage\n"
        ));
    }
    let local = match unsafe { entry::install(processor, stack.clone(), &material.local) } {
        Ok(local) => local,
        Err(entry::Failure::Entry) => terminal.reject(format_args!(
            "FAIL Limen boot: entry changed before processor admission\n"
        )),
        Err(entry::Failure::Protection) => terminal.reject(format_args!(
            "FAIL Limen boot: local protection is not idle\n"
        )),
    };
    #[cfg(target_arch = "riscv64")]
    // The actual hart and its ordinary stack are installed before using CSRs.
    let reception = Supervisor::take()
        .unwrap_or_else(|_| terminal.reject(format_args!("FAIL Limen boot: local reception\n")));
    treaty::deliver(Admission {
        processor: ProcessorId::new(processor),
        terminal,
        stack,
        facts,
        descriptions,
        physical_stacks,
        #[cfg(limen_cooperative)]
        major: unsafe { local.major() },
        #[cfg(target_arch = "riscv64")]
        reception,
    })
}
