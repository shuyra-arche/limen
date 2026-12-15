//! QEMU virt: two physical source routes in the original supervisor context.

#[path = "../../../../units/communication/plic.rs"]
mod binding;
use limen_server::{
    units::communication::interrupt::Progress, utils::sync::treaty::TurnMode::Slow,
};
use metal::boot::treaty as boot_diagnostic;
use metal::interrupt::treaty::{ClaimConfirmation, ClaimId, Completion, HardwareClaim, Receive};

#[path = "../../claim.rs"]
mod claim_consumer;
#[path = "../../completion.rs"]
mod consumer;
#[path = "../../route.rs"]
mod route_consumer;
#[path = "rtc.rs"]
mod rtc;

use metal::model::{InternalAddress, PhysicalRange};
use {
    limen_server::entry::boot::Boot,
    metal::{
        chrono::treaty::Clock,
        interrupt::treaty::reception::{Barrier, supervisor::Supervisor},
        memory::access::treaty::register::RegisterWindow,
    },
    metal_riscv64::{
        chrono::{counter::Counter, description::RiscvTimebase},
        interrupt::plic::{
            ContextSlot, Controller, Destination, Failure, Limits, Route, RouteSlot, RouteState,
            Source, SourceSlot, State,
        },
    },
};

fn mapped(range: PhysicalRange) -> RegisterWindow<'static> {
    unsafe { RegisterWindow::admit(range, InternalAddress::new(range.start().get())) }.unwrap()
}

fn synchronize() {
    unsafe { core::arch::asm!("fence iorw, iorw", options(nostack)) };
}

fn receive(clock: &Clock) {
    let deadline = clock.sample().unwrap().count() + clock.frequency().get() * 2;
    assert_eq!(
        unsafe { super::reception::receive(deadline) },
        (1usize << 63) | 9
    );
}

pub(super) fn check(boot: &Boot<'_>, local: &mut Supervisor) {
    let tree = boot.device_tree_description().unwrap();
    let uart = tree.find_path(b"/soc/serial@10000000").unwrap().unwrap();
    assert!(uart.compatible(b"ns16550a").unwrap());
    let rtc = tree
        .nodes()
        .find(|node| node.compatible(b"google,goldfish-rtc").unwrap())
        .unwrap();
    let mut serial = mapped(uart.register(0).unwrap());
    let mut alarm = mapped(rtc.register(0).unwrap());
    rtc::clear(&mut alarm);
    let cpus = boot.riscv_cpus();
    let hart = boot.processor() as u64;
    let uart_source = Source::read(&tree, uart).unwrap();
    let rtc_source = Source::read(&tree, rtc).unwrap();
    let domain = uart_source.controller();
    let destination = Destination::read(&tree, cpus, domain, hart).unwrap();
    let other = Destination::read(&tree, cpus, domain, hart ^ 1).unwrap();
    let route = Route::connect(uart_source, destination).unwrap();
    let rtc_route = Route::connect(rtc_source, destination).unwrap();
    let other_rtc_route = Route::connect(rtc_source, other).unwrap();
    let index = destination.number();
    let other_index = other.number();
    assert_ne!(index, other_index);
    let uart_id = uart_source.number();
    let rtc_id = rtc_source.number();
    assert_ne!(rtc_id, uart_id);
    assert_eq!(rtc_id / 32, uart_id / 32, "sources share an enable word");
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let counter = unsafe { Counter::admit::<guest::CounterRegister>(timebase, hart) }.unwrap();
    let clock = counter.clock();
    let physical = domain.registers().start();
    let mut mapping = mapped(domain.registers());
    // QEMU virt uses the SiFive-compatible three-bit priority/threshold.
    // The chosen policy is nondefault so a constant mechanism cannot pass.
    let limits = Limits::new(7, 7).unwrap();
    let threshold = 0x20_0000 + index * 4096;
    let inherited = unsafe { mapping.read_u32(threshold) }.unwrap();
    let rtc_priority = rtc_id as usize * 4;
    let inherited_rtc_priority = unsafe { mapping.read_u32(rtc_priority) }.unwrap();
    let enable_word = |context| 0x2000 + context * 128 + rtc_id as usize / 32 * 4;
    let rtc_bit = 1 << (rtc_id % 32);
    let mut contexts = [const { ContextSlot::EMPTY }; 2];
    let mut sources = [const { SourceSlot::EMPTY }; 2];
    let mut routes = [const { RouteSlot::EMPTY }; 2];
    let mut controller =
        unsafe { Controller::admit(domain, limits, &mut contexts, &mut sources, &mut routes) }
            .unwrap();
    let mut other_binding = {
        let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
        // The second firmware Hart stays parked and its local reception is
        // masked. Prepare both real contexts without minting its authority.
        let binding = unsafe {
            assert_eq!(domain.prepare(destination, 8), Err(Failure::Scope));
            domain.prepare(destination, 1).unwrap();
            domain.prepare(other, 2).unwrap();
            let mut binding = domain.reserve(other_rtc_route, 4).unwrap();
            assert!(matches!(domain.reserve(rtc_route, 3), Err(Failure::Busy)));
            route_consumer::publish(&mut domain.control(&mut binding).unwrap());
            assert_eq!(
                domain.open(other_index, &mut local.external),
                Err(Failure::Scope)
            );
            binding
        };
        assert_eq!(domain.cancel(other_index), Err(Failure::Busy));
        binding
    };
    assert_eq!(unsafe { mapping.read_u32(rtc_priority) }.unwrap(), 4);
    assert_eq!(
        unsafe { mapping.read_u32(enable_word(index)) }.unwrap() & rtc_bit,
        0
    );
    assert_eq!(
        unsafe { mapping.read_u32(enable_word(other_index)) }.unwrap() & rtc_bit,
        rtc_bit
    );
    // This one-shot guest has no old uses of the fixture's private RAM.
    let mut software = unsafe { binding::Fixture::new(boot, physical, rtc_id) };
    let first;
    let (prior, mut rtc_binding) = {
        let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
        assert_eq!(
            unsafe { domain.open(index, &mut local.timer) },
            Err(Failure::Scope)
        );
        let (mut uart_binding, rtc_binding) = unsafe {
            route_consumer::mask(&mut domain.control(&mut other_binding).unwrap());
            route_consumer::retire(&mut domain.control(&mut other_binding).unwrap());
            domain.cancel(other_index).unwrap();
            assert!(matches!(domain.reserve(route, 8), Err(Failure::Scope)));
            domain.open(index, &mut local.external).unwrap();
            let mut uart_binding = domain.reserve(route, 2).unwrap();
            let mut rtc_binding = domain.reserve(rtc_route, 3).unwrap();
            assert!(domain.control(&mut other_binding).is_err());
            route_consumer::publish(&mut domain.control(&mut uart_binding).unwrap());
            {
                let mut native = domain.control(&mut rtc_binding).unwrap();
                software.irq.attach(software.binding, &native).unwrap();
                first = software.program(0);
                assert_eq!(
                    software.irq.drive(first, &mut native),
                    Ok(Progress::Completed)
                );
            }
            assert!(matches!(domain.reserve(rtc_route, 3), Err(Failure::Busy)));
            (uart_binding, rtc_binding)
        };
        assert_eq!(unsafe { serial.read_u8(1) }, Ok(0));
        assert_eq!(unsafe { serial.read_u8(3) }.unwrap() & 0x80, 0);
        assert!(domain.claim(index, &local.external).unwrap().is_none());

        let mut prior: Option<ClaimConfirmation> = None;
        for round in 0..2 {
            unsafe {
                serial.write_u8(1, 2).unwrap();
                serial.write_u8(0, b' ').unwrap();
            }
            synchronize();
            receive(clock);
            let receipt = {
                let mut receiver = domain.receiver(destination, &local.external).unwrap();
                let claim = claim_consumer::receive(&mut receiver, uart_id).unwrap();
                assert!(claim.expected());
                claim.identity()
            };
            assert_eq!(receipt.context(), index as u64);
            assert_eq!(receipt.controller(), physical);
            assert!(prior.is_none_or(|old| receipt.round() > old.id().round()));
            assert_eq!(unsafe { serial.read_u8(2) }.unwrap() & 0x0f, 2);
            unsafe { serial.write_u8(1, 0) }.unwrap();
            assert_eq!(unsafe { serial.read_u8(1) }, Ok(0));
            route_consumer::mask(&mut domain.control(&mut uart_binding).unwrap());
            assert_eq!(domain.route_state(uart_id), Ok(RouteState::Masked));
            assert_eq!(domain.route_state(rtc_id), Ok(RouteState::Enabled));
            let mut receiver = domain.receiver(destination, &local.external).unwrap();
            {
                let mut original = claim_consumer::pending(&mut receiver, receipt);
                assert!(original.expected());
                assert_eq!(
                    HardwareClaim::confirm(&mut original, ClaimConfirmation::observe(receipt)),
                    Err(Failure::Busy)
                );
                unsafe { consumer::finish(&mut original, uart_id, Completion::AwaitingAcceptance) };
            }
            let mut original = claim_consumer::pending(&mut receiver, receipt);
            if let Some(old) = prior {
                // Same controller, context and source. Even genuine acceptance
                // for the previous round cannot retire this completion.
                for stale in [ClaimConfirmation::observe(old.id()), old] {
                    assert_eq!(
                        HardwareClaim::confirm(&mut original, stale),
                        Err(Failure::Scope)
                    );
                }
            }
            // QEMU virt accepts this enabled context's exact completion on the
            // original MMIO write. Device drain is asserted independently.
            prior = Some(unsafe { confirm_accepted(&mut original, receipt) });
            assert!(receiver.pending_claim().unwrap().is_none());
            if round == 0 {
                unsafe { route_consumer::resume(&mut domain.control(&mut uart_binding).unwrap()) };
            }
        }
        unsafe { route_consumer::retire(&mut domain.control(&mut uart_binding).unwrap()) };
        assert_eq!(domain.route_state(rtc_id), Ok(RouteState::Enabled));
        (prior.unwrap().id(), rtc_binding)
    };
    assert_eq!(unsafe { mapping.read_u32(threshold) }.unwrap(), 1);
    assert_eq!(unsafe { mapping.read_u32(rtc_priority) }.unwrap(), 3);
    assert_eq!(
        unsafe { mapping.read_u32(enable_word(other_index)) }.unwrap() & rtc_bit,
        0
    );
    rtc::arm(&mut alarm, 1_000_000);
    receive(clock);
    {
        let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
        let mut receiver = domain.receiver(destination, &local.external).unwrap();
        let mut direct = claim_consumer::receive(&mut receiver, rtc_id).unwrap();
        let ticket = direct.identity();
        software
            .irq
            .receive(software.binding, &direct, false, Slow)
            .unwrap();
        software.consume();
        rtc::clear(&mut alarm);
        unsafe {
            consumer::finish(&mut direct, rtc_id, Completion::AwaitingAcceptance);
            confirm_accepted(&mut direct, ticket);
            software.irq.settled(software.binding, ticket).unwrap();
        }
        let mut native = domain.control(&mut rtc_binding).unwrap();
        route_consumer::mask(&mut native);
        unsafe { software.irq.cleared(first, &native) }.unwrap();
    }
    assert_eq!(unsafe { mapping.read_u32(rtc_priority) }.unwrap(), 0);
    assert_eq!(unsafe { mapping.read_u32(threshold) }.unwrap(), 1);
    assert_eq!(
        unsafe { mapping.read_u32(enable_word(index)) }.unwrap() & rtc_bit,
        rtc_bit
    );
    rtc::arm(&mut alarm, 1_000_000);
    let program;
    let pending_word = 0x1000 + rtc_id as usize / 32 * 4;
    let deadline = clock.sample().unwrap().count() + clock.frequency().get() * 2;
    while unsafe { mapping.read_u32(pending_word) }.unwrap() & rtc_bit == 0 {
        assert!(
            clock.sample().unwrap().count() < deadline,
            "masked RTC did not reach the gateway"
        );
    }
    {
        let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
        assert!(domain.claim(index, &local.external).unwrap().is_none());
        let mut native = domain.control(&mut rtc_binding).unwrap();
        program = software.program(1);
        assert_eq!(
            unsafe { software.irq.drive(program, &mut native) },
            Ok(Progress::Completed)
        );
    }
    receive(clock);
    let receipt = {
        let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
        let mut receiver = domain.receiver(destination, &local.external).unwrap();
        let claim = claim_consumer::receive(&mut receiver, rtc_id).unwrap();
        assert!(claim.expected());
        assert!(claim.identity().round() > prior.round());
        software
            .irq
            .receive(software.binding, &claim, true, Slow)
            .unwrap();
        let old = software.irq.take(software.binding, Slow).unwrap();
        software.irq.recover(old).unwrap();
        let next = software.irq.take(software.binding, Slow).unwrap();
        assert!(software.irq.publish(old, Slow).is_err());
        software.irq.publish(next, Slow).unwrap();
        assert!(software.irq.publish(next, Slow).is_err());
        software.consume();
        claim.identity()
    };
    rtc::clear(&mut alarm);
    let mut domain = unsafe { controller.access(&mut mapping, Barrier::native()) }.unwrap();
    let mut receiver = domain.receiver(destination, &local.external).unwrap();
    let mut original = claim_consumer::pending(&mut receiver, receipt);
    unsafe {
        consumer::finish(&mut original, rtc_id, Completion::AwaitingAcceptance);
        confirm_accepted(&mut original, receipt);
    }
    assert!(domain.claim(index, &local.external).unwrap().is_none());
    unsafe {
        route_consumer::mask(&mut domain.control(&mut rtc_binding).unwrap());
        software.irq.settled(software.binding, receipt).unwrap();
        software.retire(program, &mut domain.control(&mut rtc_binding).unwrap());
    }
    // Reuse the same IRQ and receiver, including a new real device claim.
    // The prior binding cannot consume a notification for this generation.
    let retired = software.binding;
    software.rebind();
    let mut second = unsafe { domain.reserve(rtc_route, 3) }.unwrap();
    let replacement = {
        let mut native = domain.control(&mut second).unwrap();
        software.irq.attach(software.binding, &native).unwrap();
        let replacement = software.program(0);
        assert_ne!(first, replacement);
        assert_eq!(
            unsafe { software.irq.drive(replacement, &mut native) },
            Ok(Progress::Completed)
        );
        replacement
    };
    rtc::arm(&mut alarm, 1_000_000);
    receive(clock);
    {
        let mut receiver = domain.receiver(destination, &local.external).unwrap();
        let mut event = claim_consumer::receive(&mut receiver, rtc_id).unwrap();
        let ticket = event.identity();
        assert!(ticket.round() > receipt.round());
        assert!(software.irq.receive(retired, &event, false, Slow).is_err());
        software
            .irq
            .receive(software.binding, &event, false, Slow)
            .unwrap();
        software.consume();
        rtc::clear(&mut alarm);
        unsafe {
            consumer::finish(&mut event, rtc_id, Completion::AwaitingAcceptance);
            confirm_accepted(&mut event, ticket);
            software.irq.settled(software.binding, ticket).unwrap();
        }
    }
    assert!(domain.claim(index, &local.external).unwrap().is_none());
    unsafe {
        route_consumer::mask(&mut domain.control(&mut second).unwrap());
        software.retire(replacement, &mut domain.control(&mut second).unwrap());
        domain.shut(index, &mut local.external).unwrap();
    }
    assert_eq!(domain.state(index), Ok(State::Shut));
    domain.detach(index).unwrap();
    assert_eq!(unsafe { mapping.read_u32(threshold) }.unwrap(), inherited);
    assert_eq!(
        unsafe { mapping.read_u32(rtc_priority) }.unwrap(),
        inherited_rtc_priority
    );
    software.finish();
    boot_diagnostic::write(
        "\nPASS IRQ binding PLIC RTC direct deferred recovery isolation reuse generations=2\n",
    );
    boot_diagnostic::write("\nPASS external-route published=2 repeated=0 independent=1\n");
    boot_diagnostic::write(
        "\nPASS plic uart=2 rtc=3 complete=5 contexts=2 shared-enable=1 duplicate=0 restored=1\n",
    );
}

/// # Safety
/// The target has established acceptance by this exact original gateway.
unsafe fn confirm_accepted(claim: &mut impl HardwareClaim, original: ClaimId) -> ClaimConfirmation {
    assert_eq!(claim.identity(), original);
    assert!(
        HardwareClaim::confirm(claim, ClaimConfirmation::observe(original))
            .is_ok_and(|state| state == Completion::AwaitingAcceptance)
    );
    let evidence = unsafe { ClaimConfirmation::platform_accepted(original) };
    assert!(
        HardwareClaim::confirm(claim, evidence).is_ok_and(|state| state == Completion::Settled)
    );
    assert!(HardwareClaim::confirm(claim, evidence).is_err());
    evidence
}
