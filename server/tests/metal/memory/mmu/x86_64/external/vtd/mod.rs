use super::super::test_firmware::Firmware;
use super::{
    Controller, Description, Error, State,
    binding::{Context, Sequence},
    command::{Change, CommandId, Operation},
    directory::{Storage, Table},
    registers::{CAPABILITY, CONTEXT, EXTENDED, IN_PROGRESS},
    translation::Visibility,
};
use crate::metal::memory::{
    access::treaty::device::DeviceWindow,
    mmu::treaty::{BindingControl, BindingEffect, BindingProgress, BindingRejection},
};
use limen_treaty::model::{InternalAddress, PhysicalAddress};

#[test]
fn binding_keeps_its_retirement_number_when_the_sequence_is_exhausted() {
    let unit = PhysicalAddress::new(0xfed9_0000);
    let context = Context {
        requester: 8,
        domain: 1,
        root: PhysicalAddress::new(0x1000),
    };
    let mut sequence = Sequence(u64::MAX - 3);

    let binding = sequence.reserve_binding(unit, context).unwrap();
    assert_eq!(
        binding.publication,
        CommandId {
            unit,
            number: u64::MAX - 2,
        }
    );
    let retirement = binding.retirement();
    assert_eq!(
        retirement,
        CommandId {
            unit,
            number: u64::MAX - 1,
        }
    );

    // Failed admission leaves the final general number available.
    assert_eq!(
        sequence.reserve_binding(unit, context),
        Err(Error::Exhausted)
    );
    assert_eq!(sequence.reserve(1), Ok(u64::MAX));
    assert_eq!(sequence.reserve(1), Err(Error::Exhausted));
    assert_eq!(binding.retirement(), retirement);
}

#[test]
fn retirement_requires_the_original_context_and_iotlb_completions() {
    check_retirement(false);
}

#[test]
fn an_unconfirmed_retirement_start_returns_the_original_ticket() {
    check_retirement(true);
}

fn check_retirement(uncertain_at_start: bool) {
    let mut description = [0; 64];
    description[..4].copy_from_slice(b"DMAR");
    description[36] = 47;
    description[48..53].copy_from_slice(&[0, 0, 16, 0, 1]);
    description[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
    let firmware = Firmware::new(description);
    let unit = firmware
        .acpi()
        .dmar()
        .unwrap()
        .unwrap()
        .units()
        .next()
        .unwrap();
    let mut registers = [0u64; 4096 / 8];
    registers[0] = 0x10;
    registers[CAPABILITY / 8] = (1 << 9) | (38 << 16) | (6 << 24);
    registers[EXTENDED / 8] = 4 << 8;
    let base = registers.as_mut_ptr().expose_provenance() as u64;
    let mut window =
        unsafe { DeviceWindow::admit(unit.registers(), InternalAddress::new(base)) }.unwrap();
    let mut root = Table::EMPTY;
    let mut contexts = Table::EMPTY;
    let mut bindings = [None];
    let mut sequence = Sequence::FRESH;
    let storage = Storage {
        bus: 0,
        root: (&mut root, PhysicalAddress::new(0x8000)),
        contexts: (&mut contexts, PhysicalAddress::new(0x9000)),
        bindings: &mut bindings,
        sequence: &mut sequence,
    };
    let mut controller =
        unsafe { Controller::admit(unit, &mut window, storage, Visibility { line: 64 }) }.unwrap();
    let context = Context {
        requester: 0x30,
        domain: 1,
        root: PhysicalAddress::new(0xa000),
    };
    let original = controller
        .storage
        .sequence
        .reserve_binding(unit.registers().start(), context)
        .unwrap();
    controller.state = State::Enabled;
    assert_eq!(
        unsafe { controller.begin_retirement(original) },
        Err(BindingRejection::Rejected(Error::Stale))
    );
    assert!(controller.unsettled_change().is_none());
    controller.storage.bindings[0] = Some(original);
    let ticket = if uncertain_at_start {
        // A directory word no longer matching its admitted Binding must
        // quarantine the old Binding before any new register command.
        let Err(BindingRejection::Unconfirmed { change, error }) =
            (unsafe { controller.begin_retirement(original) })
        else {
            panic!("retirement with a changed directory must retain the original binding");
        };
        assert_eq!(error, Error::Unconfirmed);
        assert_eq!(controller.registers.read(CONTEXT), 0);
        change
    } else {
        // Start after denying context publication. Native cache writeback
        // and publication itself are covered by the q35 guest.
        controller.pending = Some((original.retirement(), Operation::Unbind(0)));
        controller.state = State::RefreshingContexts;
        controller.registers.write(CONTEXT, IN_PROGRESS);
        let ticket = controller.pending_change(original).unwrap();
        assert_eq!(controller.observe(original.publication), Err(Error::Stale));
        assert_eq!(controller.observe_change(ticket), BindingProgress::Pending);
        controller.registers.write(CONTEXT, 1 << 59);
        assert_eq!(controller.observe_change(ticket), BindingProgress::Pending);
        assert_eq!(controller.storage.bindings[0], Some(original));
        controller.registers.write(controller.registers.iotlb(), 0);
        ticket
    };
    assert_eq!(ticket.command(), original.retirement());
    assert_eq!(ticket.effect(), BindingEffect::Unbound(original));
    assert_eq!(
        controller.pending(),
        Some((original.retirement(), Change::Unbound(original)))
    );
    assert_eq!(
        controller.observe_change(ticket),
        BindingProgress::Unconfirmed(Error::Unconfirmed)
    );
    let recovered = controller.pending_change(original).unwrap();
    assert_eq!(recovered, ticket);
    assert_eq!(
        controller.observe_change(recovered),
        BindingProgress::Unconfirmed(Error::Unconfirmed)
    );
    assert_eq!(controller.storage.bindings[0], Some(original));
    assert_eq!(controller.storage.contexts.0.0[0x30], [0; 2]);
}

#[test]
fn capability_description_retains_words_and_legacy_limits() {
    let capability = (1 << 9) | (38 << 16) | (6 << 24) | (3 << 40) | (3 << 54);
    let extended = 4 << 8;
    let description = Description::describe(0x10, capability, extended).unwrap();
    assert_eq!(description.source(), (0x10, capability, extended));
    assert!(description.supports_39());
    assert_eq!(description.iotlb_base(), 0x40);
    assert_eq!(description.fault_base(), 0x60);
    assert_eq!(description.fault_count(), 4);
    assert_eq!(description.drain(), 3 << 48);
    assert!(
        !Description::describe(0x10, (capability & !(0x3f << 16)) | (37 << 16), extended)
            .unwrap()
            .supports_39()
    );
    for nd in 0..7 {
        let description = Description::describe(0x10, capability | nd, extended).unwrap();
        let format = description.format(48);
        assert_eq!(format.domain_limit, 1u32 << (4 + 2 * nd).min(16));
        assert_eq!(format.address_mask, ((1u64 << 48) - 1) & !0xfff);
    }
    for (version, cap, ext) in [
        (0x20, capability, extended),
        (0x10, capability | 7, extended),
        (0x10, capability | (1 << 4), extended),
        (0x10, capability, extended | (1 << 43)),
        (0x10, capability & !(0x1f << 8), extended),
    ] {
        assert_eq!(
            Description::describe(version, cap, ext),
            Err(Error::Unsupported)
        );
    }
}
