//! An independent provider retains its diagnostic and original recovery state
//! across the same erased StopTimer boundary used by Fund. The controlled
//! registers exercise the adapter contract, not privileged hardware execution.

use core::{cell::Cell, num::NonZeroU64};
use metal::{
    chrono::{
        Register,
        treaty::{Clock, Deadline},
    },
    interrupt::treaty::{
        AbsoluteTimer, ApicFailure, ComparatorFailure, ReceptionFailure, ReminderProgress,
        StopFailure, StopSource, StopTimer, TimerEffect, TimerReceipt, reception::timer::Failure,
    },
    processor::treaty::{Interrupt, ProcessorId},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BoardFault {
    Original(Failure),
    CaptureLost { channel: u32, generation: u64 },
}

// This conversion is legal in an independent provider crate. Common Metal
// does not enumerate BoardFault or choose a different hardware family's code.
impl From<BoardFault> for StopFailure {
    fn from(value: BoardFault) -> Self {
        Self::new(value)
    }
}

#[test]
fn native_failures_keep_their_type_value_and_padding() {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Padded {
        channel: u8,
        generation: u64,
    }
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Other {
        channel: u8,
        generation: u64,
    }
    fn transferable<T: Send + Sync>() {}
    transferable::<StopFailure>();
    assert_eq!(size_of::<Padded>(), size_of::<Other>());
    assert!(size_of::<Padded>() > size_of::<u8>() + size_of::<u64>());
    let original = Padded {
        channel: 7,
        generation: 11,
    };
    let failure = StopFailure::new(original);
    let copied = failure;
    assert_eq!(copied, failure);
    assert_eq!(copied.native::<Padded>(), Some(original));
    assert_eq!(copied.native::<Other>(), None);
    assert_ne!(
        failure,
        StopFailure::new(Other {
            channel: 7,
            generation: 11
        })
    );
    assert_ne!(
        failure,
        StopFailure::new(Padded {
            channel: 7,
            generation: 12
        })
    );
    assert!(format!("{copied:?}").contains("Padded { channel: 7, generation: 11 }"));

    let rv = StopFailure::from(Failure::Firmware(-7));
    assert_eq!(rv.native::<Failure>(), Some(Failure::Firmware(-7)));
    let arm = StopFailure::from(ReceptionFailure::Comparator(ComparatorFailure::Unconfirmed));
    assert_eq!(
        arm.native::<ReceptionFailure>(),
        Some(ReceptionFailure::Comparator(ComparatorFailure::Unconfirmed))
    );
    let x86 = StopFailure::from(ApicFailure::Busy);
    assert_eq!(x86.native::<ApicFailure>(), Some(ApicFailure::Busy));
    assert_eq!(rv.native::<ReceptionFailure>(), None);
    assert_eq!(StopFailure::new(()).native::<()>(), Some(()));
}

struct Counter;

// Controlled monotonic test register; each Clock keeps this source and rate.
unsafe impl Register for Counter {
    type Description<'a> = ();
    type Failure = ();
    unsafe fn frequency(_: &()) -> Result<NonZeroU64, ()> {
        Ok(NonZeroU64::new(1_000).unwrap())
    }
    unsafe fn read() -> u64 {
        10
    }
}

struct Registers {
    comparison: Option<u64>,
    writes: usize,
}

struct BoardTimer<'a> {
    registers: &'a mut Registers,
    clock: &'a Clock,
    readable: &'a Cell<bool>,
    pending: Option<TimerEffect>,
    confirmed: Option<u64>,
}

impl BoardTimer<'_> {
    fn lost(&self) -> BoardFault {
        BoardFault::CaptureLost {
            channel: 7,
            generation: 11,
        }
    }
    fn write(&mut self, target: u64) -> Result<(), BoardFault> {
        self.pending = Some(TimerEffect::Programming {
            previous: self.confirmed,
            requested: target,
        });
        self.registers.comparison = Some(target);
        self.registers.writes += 1;
        self.confirm_effect()
    }
}

// The fixture exclusively owns its controlled comparator and clock; every
// issued write remains pending until readback is enabled by the environment.
unsafe impl AbsoluteTimer for BoardTimer<'_> {
    type Failure = BoardFault;
    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), BoardFault> {
        if self.pending.is_some() || self.confirmed.is_some() {
            return Err(BoardFault::Original(Failure::Busy));
        }
        let count = self
            .clock
            .count_for(target)
            .ok_or(BoardFault::Original(Failure::Scope))?;
        self.write(count)
    }
    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), BoardFault> {
        if self.pending.is_some() {
            return Err(BoardFault::Original(Failure::Busy));
        }
        let count = self
            .clock
            .count_for(target)
            .ok_or(BoardFault::Original(Failure::Scope))?;
        match self.confirmed {
            Some(old) if count < old => self.write(count),
            Some(old) if count == old => Ok(()),
            _ => Err(BoardFault::Original(Failure::Range)),
        }
    }
    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, BoardFault> {
        if self.pending.is_some() {
            return Err(self.lost());
        }
        Ok(self.confirmed.map(|count| self.clock.deadline(count)))
    }
    fn due(&self) -> Result<bool, BoardFault> {
        self.confirmed_deadline()?;
        Ok(self.confirmed.is_some_and(|count| count <= 10))
    }
    fn pending_effect(&self) -> Result<Option<TimerEffect>, BoardFault> {
        Ok(self.pending)
    }
    fn confirm_effect(&mut self) -> Result<(), BoardFault> {
        if self.pending.is_none() {
            return Ok(());
        }
        if !self.readable.get() {
            return Err(self.lost());
        }
        self.confirmed = self.registers.comparison;
        self.pending = None;
        Ok(())
    }
    unsafe fn clear(&mut self) -> Result<(), BoardFault> {
        self.confirm_effect()?;
        if self.confirmed.is_some() {
            self.pending = Some(TimerEffect::Clearing);
            self.registers.comparison = None;
            self.registers.writes += 1;
            self.confirm_effect()?;
        }
        Ok(())
    }
    unsafe fn stop_due(&mut self) -> Result<(), BoardFault> {
        if !self.due()? {
            return Err(BoardFault::Original(Failure::Busy));
        }
        unsafe { self.clear() }
    }
}

impl StopTimer for BoardTimer<'_> {
    fn clock(&self) -> &Clock {
        self.clock
    }
    fn coverage(&mut self) -> Result<Deadline<'_>, BoardFault> {
        self.confirmed_deadline()?
            .ok_or(BoardFault::Original(Failure::Busy))
    }
    unsafe fn accept_interrupt<'frame>(
        &mut self,
        _: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, BoardFault> {
        Ok(None)
    }
    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, BoardFault> {
        unsafe { self.clear() }?;
        Ok(ReminderProgress::Idle)
    }
}

#[test]
fn independent_failure_preserves_pending_write_and_returns_its_original_owner() {
    assert_eq!(size_of::<BoardFault>(), 24);
    let clock = unsafe { Clock::from_register::<Counter>(ProcessorId::new(3), &()) }.unwrap();
    let readable = Cell::new(false);
    let mut registers = Registers {
        comparison: None,
        writes: 0,
    };
    let original_registers = core::ptr::from_mut(&mut registers);
    let mut source = StopSource::new(BoardTimer {
        registers: &mut registers,
        clock: &clock,
        readable: &readable,
        pending: None,
        confirmed: None,
    });
    let timer: &mut dyn StopTimer<Failure = StopFailure> = &mut source;
    let failure = timer.arm_at(clock.deadline(50)).unwrap_err();
    assert_eq!(
        failure.native::<BoardFault>(),
        Some(BoardFault::CaptureLost {
            channel: 7,
            generation: 11
        })
    );
    let pending = Some(TimerEffect::Programming {
        previous: None,
        requested: 50,
    });
    assert_eq!(timer.pending_effect().unwrap(), pending);
    assert_eq!(timer.confirm_effect(), Err(failure));
    assert_eq!(timer.pending_effect().unwrap(), pending);
    assert_eq!(
        timer
            .arm_at(clock.deadline(60))
            .unwrap_err()
            .native::<BoardFault>(),
        Some(BoardFault::Original(Failure::Busy))
    );
    assert_eq!(timer.pending_effect().unwrap(), pending);

    // Moving out preserves the very same provider, original register borrow
    // and unconfirmed write. It cannot silently turn the owner into idle.
    let mut original = source.into_inner();
    assert_eq!(core::ptr::from_mut(original.registers), original_registers);
    assert_eq!(original.registers.writes, 1);
    assert_eq!(original.pending_effect().unwrap(), pending);
    readable.set(true);
    original.confirm_effect().unwrap();
    assert_eq!(original.registers.writes, 1);
    assert_eq!(original.pending_effect().unwrap(), None);
    assert_eq!(clock.count_for(original.coverage().unwrap()), Some(50));
    original.confirm_effect().unwrap();
    assert_eq!(original.registers.writes, 1);
    // Successful recovery does not overwrite an earlier returned diagnostic.
    assert_eq!(failure.native::<BoardFault>(), Some(original.lost()));
    unsafe { original.settle_idle() }.unwrap();
    assert_eq!(original.registers.writes, 2);
    assert!(original.confirmed_deadline().unwrap().is_none());
}
