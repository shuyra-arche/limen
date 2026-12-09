//! Two genuine RTC assertions across separate User PLIC claim generations.

use super::{PAGE, Tree, device, user};
use limen_server::{
    cross::continuation::Current,
    metal::{
        interrupt::{
            riscv64::{
                external::{
                    Barrier,
                    plic::{
                        ContextSlot, Controller, Destination, Limits, Route, RouteSlot, Source,
                        SourceSlot, State,
                    },
                },
                internal::supervisor::Reception,
            },
            treaty::{ClaimConfirmation, ClaimId, Completion, HardwareClaim, RouteControl},
        },
        memory::{
            access::treaty::register::RegisterMapping, mmu::internal::riscv64::context::Context,
        },
        platform::{boot::treaty::write, description::treaty::devicetree::DeviceTree},
        processor::treaty::{RiscvCpus, RuntimeTrap, UserExternalReturn},
    },
};
use limen_treaty::model::{Alignment, InternalAddress, PhysicalRange};

#[path = "../../../../../interrupt/riscv64/external/rtc.rs"]
mod rtc;

fn discover<'tree>(tree: &DeviceTree<'tree>) -> (Source<'tree>, PhysicalRange) {
    let alarm = tree
        .nodes()
        .find(|node| node.compatible(b"google,goldfish-rtc").unwrap())
        .unwrap();
    (
        Source::read(tree, alarm).unwrap(),
        alarm.register(0).unwrap(),
    )
}

pub(super) fn map_devices(tree: &mut Tree<'_>, description: &DeviceTree<'_>) {
    let (source, rtc) = discover(description);
    let page = Alignment::new(PAGE).unwrap();
    // These exact aperture pages are original platform-reserved MMIO, not RAM
    // or User mappings. The real PLIC Access owns the full advertised window.
    for range in [source.controller().registers(), rtc] {
        let mapped = PhysicalRange::new(
            range.start().align_down(page),
            range.end().align_up(page).unwrap(),
        )
        .unwrap();
        device::map_registers(tree, mapped);
    }
}

#[inline(never)]
pub(super) fn check(
    current: &Current,
    trap: &'static RuntimeTrap,
    tree: &DeviceTree<'_>,
    mut line: Reception,
) {
    let occupied = current.occupancy().unwrap();
    let root = Context::current().unwrap();
    let (source, rtc_range) = discover(tree);
    assert_eq!(line.hart(), occupied.processor() as u64);
    let cpus = RiscvCpus::read(tree).unwrap().unwrap();
    let description = source.controller();
    let destination = Destination::read(tree, &cpus, description, line.hart()).unwrap();
    let index = destination.number();
    let actual = description.registers();
    let route = Route::connect(source, destination).unwrap();
    let map = |range: PhysicalRange| unsafe {
        // The current Unit retains the installed shared root, including both
        // original MMIO mappings, through all native use without leaving.
        RegisterMapping::admit(range, InternalAddress::new(range.start().get()), current)
            .ok()
            .unwrap()
    };
    let mut mapped = map(actual);
    let mut registers = mapped.window();
    let mut mapped_rtc = map(rtc_range);
    let mut alarm = mapped_rtc.window();
    rtc::clear(&mut alarm);
    let mut contexts = [ContextSlot::EMPTY];
    let mut sources = [SourceSlot::EMPTY];
    let mut routes = [RouteSlot::EMPTY];
    let mut controller = unsafe {
        Controller::admit(
            description,
            Limits::new(7, 7).unwrap(),
            &mut contexts,
            &mut sources,
            &mut routes,
        )
    }
    .unwrap();
    let mut access = unsafe { controller.access(&mut registers, Barrier::native()) }.unwrap();
    unsafe { access.prepare(destination, 1) }.unwrap();
    let mut original_route = unsafe { access.reserve(route, 3) }.unwrap();
    unsafe {
        access
            .control(&mut original_route)
            .unwrap()
            .publish()
            .unwrap();
    }
    let mut prior: Option<ClaimId> = None;
    for _ in 0..2 {
        user::user_wait(false);
        let waits = user::wait_code();
        let initial = current
            .enter_user_step(current.user_step().unwrap(), || unsafe {
                trap.enter_user(user::prepare_wait(trap, root))
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            (initial.report().cause, initial.report().pc),
            (8, waits.start - 4)
        );
        let original = initial.after_call().unwrap();

        let (accepted, report) = current
            .enter_user_step(current.user_step().unwrap(), || {
                // Room's ordinary continuation gate still requires every
                // individual line masked. Arm only after that Turn returns.
                if prior.is_none() {
                    unsafe { access.open(index, &mut line) }.unwrap();
                } else {
                    unsafe { access.resume_reception(index, &mut line) }.unwrap();
                }
                let mut receiver = access.receiver(destination, &line).unwrap();
                // The delay is a guest stimulus, not a processor bound.
                rtc::arm(&mut alarm, 20_000_000);
                let result = unsafe { trap.enter_user_for_plic(original, &mut receiver) }
                    .map_err(|(_, error)| error)
                    .unwrap();
                let mut capture = match result {
                    UserExternalReturn::External(capture) => capture,
                    UserExternalReturn::Trap(trap) => {
                        panic!("wanted external User trap: {:?}", trap.report())
                    }
                };
                let report = capture.report();
                assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 9);
                assert!(waits.contains(&report.pc));
                assert_eq!((report.tp, report.gp), (0x25, 0x37));
                assert_eq!(current.occupancy(), Ok(occupied));
                let receipt = {
                    let claim = capture.claim().unwrap().unwrap();
                    assert!(claim.expected());
                    claim.identity()
                };
                assert_eq!(receipt.controller(), actual.start());
                assert_eq!(receipt.context(), index as u64);
                assert_eq!(receipt.source(), source.number());
                assert!(prior.is_none_or(|old| receipt.round() > old.round()));
                let Err((mut capture, _)) = capture.settle() else {
                    panic!("the exact reported claim is still live");
                };
                rtc::clear(&mut alarm);
                {
                    let mut original = capture.claim().unwrap().unwrap();
                    assert_eq!(original.identity(), receipt);
                    assert_eq!(
                        unsafe { original.finish() },
                        Ok(Completion::AwaitingAcceptance)
                    );
                }
                let Err((mut capture, _)) = capture.settle() else {
                    panic!("the write is not controller acceptance");
                };
                {
                    let mut original = capture.claim().unwrap().unwrap();
                    assert_eq!(original.identity(), receipt);
                    assert_eq!(
                        HardwareClaim::confirm(&mut original, ClaimConfirmation::observe(receipt)),
                        Ok(Completion::AwaitingAcceptance)
                    );
                    if let Some(old) = prior {
                        assert!(
                            HardwareClaim::confirm(&mut original, ClaimConfirmation::observe(old))
                                .is_err()
                        );
                    }
                    // On this declared QEMU virt PLIC profile, completion with the
                    // original enabled context is accepted on the ordered MMIO write.
                    // Servicing the RTC and repeated actual delivery are checked separately.
                    let evidence = unsafe { ClaimConfirmation::platform_accepted(receipt) };
                    assert_eq!(
                        HardwareClaim::confirm(&mut original, evidence),
                        Ok(Completion::Settled)
                    );
                    assert!(HardwareClaim::confirm(&mut original, evidence).is_err());
                }
                let accepted = capture.settle().ok().unwrap();
                assert_eq!(accepted.report(), report);
                (accepted, report)
            })
            .unwrap();
        let receipt = accepted.claim();
        access.pause_reception(index, &mut line).unwrap();
        assert_eq!(access.state(index), Ok(State::Open));
        let next = accepted.resume().unwrap();
        user::user_wait(true);
        let exit = current
            .enter_user_step(current.user_step().unwrap(), || unsafe {
                trap.enter_user(next)
            })
            .unwrap()
            .unwrap()
            .report();
        assert_eq!((exit.cause, exit.arguments[0]), (8, 0x725));
        assert_eq!(
            (exit.stack, exit.tp, exit.gp),
            (report.stack, report.tp, report.gp)
        );
        assert_eq!(Context::current(), Some(root));
        assert_eq!(current.occupancy(), Ok(occupied));
        prior = Some(receipt);
    }
    {
        let mut route = access.control(&mut original_route).unwrap();
        route.mask().unwrap();
        unsafe { route.retire().unwrap() };
    }
    unsafe { access.shut(index, &mut line) }.unwrap();
    assert_eq!(access.state(index), Ok(State::Shut));
    access.detach(index).unwrap();
    write(
        "PASS actual User RTC external IRQ, exact PLIC claim drained and occupied frame resumed\n",
    );
}
