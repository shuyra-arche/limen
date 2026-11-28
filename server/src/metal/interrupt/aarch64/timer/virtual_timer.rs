//! Programming of the original PE's virtual comparator and timer PPI.

use core::arch::asm;

use super::{Failure, GenericTimer, State};
use crate::metal::{
    chrono::{
        aarch64::counter::VirtualCounter,
        treaty::{Clock, Deadline},
    },
    interrupt::{
        aarch64::gic::{
            cpu_interface::Claim,
            redistributor::input::{Ppi, StoppedPpi},
        },
        treaty::{AbsoluteTimer, TimerEffect, absolute::Sealed},
    },
    processor::treaty::Interrupt,
};

const ENABLE: u64 = 1;
const MASK: u64 = 2;
const PENDING: u64 = 4;

/// Exclusive programming of one actual virtual comparator.
#[must_use]
pub struct VirtualTimer<'scope, 'tree, 'map> {
    clock: &'scope Clock,
    ppi: &'scope mut Ppi<'tree, 'map>,
    state: State,
}

impl<'scope, 'tree, 'map> VirtualTimer<'scope, 'tree, 'map> {
    /// # Safety
    /// The local virtual comparator and the actual PPI belong to this
    /// participant. EL1 has virtual counter and comparator access. Retain
    /// the original clock offset and source association while admitted. The
    /// GIC owner retains the qualified Frame and completes its native receipt.
    /// The preceding comparator has no outstanding stop or wake promise.
    pub unsafe fn admit(
        description: GenericTimer<'tree>,
        counter: &'scope VirtualCounter<'tree>,
        ppi: &'scope mut Ppi<'tree, 'map>,
    ) -> Result<Self, Failure> {
        let clock = counter.clock();
        if counter.source() != description.source()
            || ppi.source() != description.source()
            || ppi.domain() != description.domain()
            || ppi.intid() != description.virtual_interrupt().intid
            || !ppi.local_to(clock.processor())
            || clock.sample().is_none()
        {
            return Err(Failure::Scope);
        }
        if !ppi.permits_programming(false) || control() & ENABLE != 0 {
            return Err(Failure::Busy);
        }
        Ok(Self {
            clock,
            ppi,
            state: State::Idle,
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Present the original input to its receiver after a confirmed native stop.
    pub fn stopped_ppi(&mut self) -> Option<StoppedPpi<'_, 'tree, 'map>> {
        self.ppi.stopped_input()
    }

    pub fn rearm_at(&mut self, deadline: Deadline<'_>) -> Result<(), Failure> {
        let State::Armed(previous) = self.state else {
            return Err(Failure::Busy);
        };
        self.program(Some(previous), deadline)
    }

    fn program(&mut self, previous: Option<u64>, deadline: Deadline<'_>) -> Result<(), Failure> {
        if !self.ppi.permits_programming(previous.is_some()) {
            return Err(Failure::Busy);
        }
        let target = self.clock.count_for(deadline).ok_or(Failure::Scope)?;
        let now = self.now()?;
        self.state.begin_program(previous, now, target)?;
        self.ppi.producing();
        unsafe {
            asm!(
                "msr cntv_cval_el0, {target}",
                "msr cntv_ctl_el0, {enable}",
                "isb",
                target = in(reg) target,
                enable = in(reg) ENABLE,
                options(nostack, preserves_flags)
            )
        };
        self.confirm_program()
    }

    /// Observe the exact outstanding CVAL and enable; no unrelated request
    /// can overwrite either comparison while its outcome is unknown.
    pub fn confirm_program(&mut self) -> Result<(), Failure> {
        self.now()?;
        let State::Programming { .. } = self.state else {
            return Err(Failure::Busy);
        };
        let compare: u64;
        unsafe { asm!("mrs {}, cntv_cval_el0", out(reg) compare, options(nostack, nomem)) };
        self.state
            .finish_program(compare, control() & (ENABLE | MASK) == ENABLE)
    }

    pub fn pending(&self) -> Result<bool, Failure> {
        Ok(self.due()? && control() & (ENABLE | MASK | PENDING) == (ENABLE | PENDING))
    }

    /// Disable the expired original comparator. The GIC PPI remains owed
    /// until the separate original claim is completed on its CPU Interface.
    pub fn stop(&mut self) -> Result<(), Failure> {
        self.stop_at(self.now()?)
    }

    /// Stop the exact comparator in its trusted IRQ context. The caller still
    /// owns the GIC claim and must complete it with the resulting stopped PPI.
    pub fn stop_in_interrupt(
        &mut self,
        interrupt: &Interrupt<'_>,
        claim: &Claim<'_, '_>,
    ) -> Result<(), Failure> {
        if !claim.matches_ppi(self.ppi) || !self.ppi.local_to(interrupt.processor().get()) {
            return Err(Failure::Scope);
        }
        let now = self
            .clock
            .sample_on_interrupt(interrupt)
            .map(|sample| sample.count())
            .ok_or(Failure::Scope)?;
        self.stop_at(now)
    }

    fn stop_at(&mut self, now: u64) -> Result<(), Failure> {
        if !matches!(self.state, State::Masking(_)) {
            self.state.begin_stop(now)?;
            unsafe {
                asm!("msr cntv_ctl_el0, {}", "isb", in(reg) MASK, options(nostack, preserves_flags))
            };
        }
        self.confirm_stop()
    }

    fn confirm_stop(&mut self) -> Result<(), Failure> {
        self.state
            .finish_stop(control() & (ENABLE | MASK) == MASK)?;
        self.ppi.stopped();
        Ok(())
    }

    fn now(&self) -> Result<u64, Failure> {
        if !self.ppi.local_to(self.clock.processor()) {
            return Err(Failure::Scope);
        }
        self.clock
            .sample()
            .map(|sample| sample.count())
            .ok_or(Failure::Scope)
    }
}

impl Sealed for VirtualTimer<'_, '_, '_> {}

impl AbsoluteTimer for VirtualTimer<'_, '_, '_> {
    type Failure = Failure;

    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), Failure> {
        if self.state != State::Idle {
            return Err(Failure::Busy);
        }
        self.program(None, target)
    }

    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), Failure> {
        self.rearm_at(target)
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, Failure> {
        self.now()?;
        match self.state {
            State::Idle => Ok(None),
            State::Armed(target) => Ok(Some(self.clock.deadline(target))),
            _ => Err(Failure::Busy),
        }
    }

    fn due(&self) -> Result<bool, Failure> {
        let now = self.now()?;
        let State::Armed(target) = self.state else {
            return Err(Failure::Busy);
        };
        Ok(now >= target)
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, Failure> {
        self.now()?;
        Ok(match self.state {
            State::Programming {
                previous,
                requested,
            } => Some(TimerEffect::Programming {
                previous,
                requested,
            }),
            State::Masking(_) => Some(TimerEffect::Clearing),
            State::Idle | State::Armed(_) => None,
        })
    }

    fn confirm_effect(&mut self) -> Result<(), Failure> {
        match self.state {
            State::Programming { .. } => self.confirm_program(),
            State::Masking(_) => {
                self.now()?;
                self.confirm_stop()
            }
            State::Idle | State::Armed(_) => Err(Failure::Busy),
        }
    }

    unsafe fn clear(&mut self) -> Result<(), Failure> {
        self.now()?;
        match self.state {
            State::Idle if control() & ENABLE == 0 => Ok(()),
            State::Armed(_) | State::Masking(_) => self.stop(),
            _ => Err(Failure::Busy),
        }
    }

    unsafe fn stop_due(&mut self) -> Result<(), Failure> {
        self.stop()
    }
}

fn control() -> u64 {
    let bits;
    unsafe { asm!("mrs {}, cntv_ctl_el0", out(reg) bits, options(nostack, nomem)) };
    bits
}
