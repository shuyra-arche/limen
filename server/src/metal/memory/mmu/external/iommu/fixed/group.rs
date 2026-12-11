//! Whole-group protection of fixed coherent DMA through RISC-V DDTP Off/Bare.
//! The platform retains all affected sources and grants before selecting Bare.
use super::selection::Selection;
use crate::{
    metal::memory::access::treaty::command::{CommandControl, Direction},
    metal::{
        memory::{
            access::treaty::{
                ram::{MappedRange, RetainedRange},
                register::RegisterWindow,
            },
            mmu::external::iommu::{DeviceOrder, Directory, Error},
        },
        platform::{description::treaty::devicetree::Node, pci::EcamBusMaster},
    },
};
use limen_treaty::model::{ExternalRange, PhysicalRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Closed,
    Opening,
    Open,
    Draining,
    Closing,
    Returned,
}

#[derive(Clone, Copy)]
enum Command {
    Unused,
    Issued(bool),
    Drained(bool),
}

/// One exact member of the original controlled PCI group and its one
/// permitted command window. Retain the backing without an active CPU borrow.
#[must_use]
pub struct Member<D: CommandControl + 'static> {
    config: EcamBusMaster<'static>,
    driver: D,
    ram: RetainedRange<'static>,
    bus: ExternalRange,
    direction: Direction,
    controller: PhysicalRange,
    input: u32,
    command: Command,
}

/// Original resources returned together after a failed admission or confirmed group stop.
pub struct Grant<D> {
    pub config: EcamBusMaster<'static>,
    pub driver: D,
    pub ram: MappedRange<'static>,
}

impl<D: CommandControl + 'static> Member<D> {
    /// # Safety
    /// The grant owns initialized, coherent, exclusive DMA-safe RAM for the
    /// entire possible command. The fixed inbound bus range maps exactly to
    /// those bytes. The driver and ECAM page belong to the same exclusive
    /// endpoint. Preserve routing, power, ordering, original data and stop
    /// paths through quiescence even if the caller is lost. Exclude reset,
    /// ATS, autonomous DMA, peer-to-peer traffic and external command sources.
    pub unsafe fn admit(
        host: Node<'_, '_>,
        controller: Node<'_, '_>,
        rid: u16,
        mut grant: Grant<D>,
        bus: ExternalRange,
        direction: Direction,
    ) -> Result<Self, (Grant<D>, Error)> {
        let checked = (|| {
            let route = host
                .pci_singleton_iommu_route(rid)
                .map_err(|_| Error::Address)?
                .ok_or(Error::Address)?;
            if route.controller != controller.id()
                || host.pci_ecam_function(rid).map_err(|_| Error::Address)?
                    != grant.config.physical()
            {
                return Err(Error::Address);
            }
            let scope = crate::metal::memory::mmu::external::iommu::registers(controller)
                .map_err(|_| Error::Address)?
                .ok_or(Error::Address)?;
            if grant.ram.physical().length() != bus.length()
                || !grant
                    .driver
                    .supports(bus.start().get(), bus.length().get(), direction)
            {
                return Err(Error::Address);
            }
            if grant.config.enabled().map_err(|_| Error::Unconfirmed)? || !grant.driver.drained() {
                return Err(Error::Busy);
            }
            Ok((scope, route.input))
        })();
        match checked {
            Ok((controller, input)) => Ok(Self {
                config: grant.config,
                driver: grant.driver,
                ram: grant.ram.into_retained(),
                bus,
                direction,
                controller,
                input,
                command: Command::Unused,
            }),
            Err(error) => Err((grant, error)),
        }
    }
    // An admitted group owns every member by value. Only its final Off
    // receipt, or a rejected group admission, can return a member.
    pub fn release(self) -> Grant<D> {
        Grant {
            config: self.config,
            driver: self.driver,
            ram: unsafe { self.ram.into_exclusive() },
        }
    }
}

#[must_use]
pub struct Group<'a, D: CommandControl + 'static, const N: usize> {
    select: Selection<'a>,
    members: [Member<D>; N],
    phase: Progress,
    cursor: usize,
    shut_requested: bool,
}

impl<'a, D: CommandControl + 'static, const N: usize> Group<'a, D, N> {
    /// # Safety
    /// The supplied nonempty set is the entire group capable of reaching
    /// this physical IOMMU. Qualify every actual function and bypass route
    /// against the trusted platform; freeze hotplug, reset, queue, debug,
    /// firmware and configuration ownership. Exclude outstanding cached
    /// translations, device-side transactions and active queues. Retain all
    /// original materials and a resident successor until Returned. The
    /// hardware coverage is global on this bus and has no subrange filter.
    pub unsafe fn admit(
        window: RegisterWindow<'a>,
        order: DeviceOrder,
        members: [Member<D>; N],
    ) -> Result<Self, (RegisterWindow<'a>, [Member<D>; N], Error)> {
        if members.is_empty() {
            return Err((window, members, Error::Capacity));
        }
        let select = match unsafe { Selection::admit(window, order) } {
            Ok(select) => select,
            Err((window, error)) => return Err((window, members, error)),
        };
        for (i, m) in members.iter().enumerate() {
            if m.controller != select.scope()
                || members[..i].iter().any(|p| {
                    p.input == m.input
                        || p.config.physical() == m.config.physical()
                        || p.bus.overlaps(m.bus)
                })
            {
                return Err((select.release(), members, Error::Address));
            }
        }
        Ok(Self {
            select,
            members,
            phase: Progress::Closed,
            cursor: 0,
            shut_requested: false,
        })
    }

    pub fn open(&mut self) -> Result<(), Error> {
        if self.phase != Progress::Closed {
            return Err(Error::Mode);
        }
        for m in self.members.iter_mut() {
            if !matches!(m.command, Command::Unused)
                || m.config.enabled().map_err(|_| Error::Unconfirmed)?
                || !m.driver.drained()
            {
                return Err(Error::Busy);
            }
        }
        // A failed write retains the original state for observation. A Busy
        // preflight before the write is retried by the same resident owner.
        let result = self.select.issue(true);
        if self.select.pending() {
            self.phase = Progress::Opening;
        }
        result
    }

    /// One original command per member, scoped to both DID and complete grant.
    /// Unknown submission keeps the original claim and cannot be replayed.
    pub fn submit(
        &mut self,
        input: u32,
        range: ExternalRange,
        direction: Direction,
    ) -> Result<(), Error> {
        if self.phase != Progress::Open {
            return Err(Error::Mode);
        }
        let m = self
            .members
            .iter_mut()
            .find(|m| m.input == input)
            .ok_or(Error::Address)?;
        if !matches!(m.command, Command::Unused) {
            return Err(Error::Busy);
        }
        if m.bus != range
            || m.direction != direction
            || !m
                .driver
                .supports(range.start().get(), range.length().get(), direction)
        {
            return Err(Error::Address);
        }
        m.command = Command::Issued(false);
        unsafe { m.config.enable() }.map_err(|_| Error::Unconfirmed)?;
        let ack = unsafe {
            m.driver
                .submit(range.start().get(), range.length().get(), direction)
        };
        m.command = Command::Issued(ack);
        if !ack {
            return Err(Error::Unconfirmed);
        }
        Ok(())
    }

    /// Observation closes further business while all previous effects retain
    /// their RAM. Member completion, PCI stop and DDTP readback are distinct.
    pub fn shut(&mut self) -> Result<(), Error> {
        match self.phase {
            Progress::Closed => {
                self.select.confirm_closed()?;
                self.phase = Progress::Returned;
                Ok(())
            }
            Progress::Opening => {
                self.shut_requested = true;
                Ok(())
            }
            Progress::Open => {
                self.phase = Progress::Draining;
                Ok(())
            }
            Progress::Draining | Progress::Closing | Progress::Returned => Ok(()),
        }
    }
    pub fn advance(&mut self) -> Result<Progress, Error> {
        match self.phase {
            Progress::Opening => {
                if self.select.observe()? == Directory::Bare {
                    self.phase = if self.shut_requested {
                        Progress::Draining
                    } else {
                        Progress::Open
                    };
                }
            }
            Progress::Draining => {
                if let Some(m) = self.members.get_mut(self.cursor) {
                    if !m.driver.drained() {
                        return Ok(Progress::Draining);
                    }
                    m.config.stop().map_err(|_| Error::Unconfirmed)?;
                    if let Command::Issued(ack) = m.command {
                        m.command = Command::Drained(ack);
                    }
                    self.cursor += 1;
                } else {
                    let result = self.select.issue(false);
                    if self.select.pending() {
                        self.phase = Progress::Closing;
                    }
                    result?;
                }
            }
            Progress::Closing => {
                if self.select.observe()? == Directory::Off {
                    self.phase = Progress::Returned;
                }
            }
            _ => (),
        }
        Ok(self.phase)
    }

    /// All grants and controls remain in this owner until the physical configuration returns.
    pub fn release(self) -> Result<(RegisterWindow<'a>, [Member<D>; N]), Self> {
        if self.phase == Progress::Returned {
            Ok((self.select.release(), self.members))
        } else {
            Err(self)
        }
    }

    /// An uncertain native acknowledgement stays distinguishable from
    /// a successful operation even after all ports and the gate have retired.
    pub fn completion(&self, input: u32) -> Result<Option<bool>, Error> {
        let m = self
            .members
            .iter()
            .find(|m| m.input == input)
            .ok_or(Error::Address)?;
        Ok(match m.command {
            Command::Drained(ack) => Some(ack),
            _ => None,
        })
    }
}
