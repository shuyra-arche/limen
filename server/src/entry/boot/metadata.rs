//! Founding supplies authority only. Directory prepayment, exact delivery,
//! installation and retirement all use the ordinary typed Pool.
use crate::{
    basis::pend::{
        EdgeMaterial, Error, Pend, PendPool,
        initial::{Handle, Initial, InitialSpend, Revoker},
    },
    utils::{
        allocator::treaty::{
            self as allocator, AllocationConstruction, Allowance, LookupObservation, MappedStorage,
            Plot,
            pool::{GroupId, GroupReceipt, GroupSlot, Growth, Pool, Stable},
        },
        sync::treaty::TurnMode::Fast,
    },
};
use core::mem::MaybeUninit;
use metal::{
    memory::access::treaty::ram::MappedRange,
    model::{Alignment, PhysicalRange},
};

/// Permanent positions outside the metadata they will eventually describe.
pub struct Storage<T: 'static> {
    spending: InitialSpend,
    growth: MaybeUninit<Growth>,
    directory: [GroupSlot<'static, T>; 1],
    pool: MaybeUninit<Pool<'static, T>>,
}

impl<T> Storage<T> {
    pub const fn new() -> Self {
        Self {
            spending: InitialSpend::new(),
            growth: MaybeUninit::uninit(),
            directory: [GroupSlot::EMPTY],
            pool: MaybeUninit::uninit(),
        }
    }

    pub fn prepare(
        &'static mut self,
        physical: PhysicalRange,
        alignment: Alignment,
    ) -> Result<Group<T>, Error> {
        if !physical.start().get().is_multiple_of(alignment.get()) {
            return Err(allocator::Error::Layout.into());
        }
        let pool = self
            .pool
            .write(Pool::new(&mut self.directory).map_err(Error::Pool)?);
        let growth = self.growth.write(Growth::new(physical));
        let (id, receiver) = pool.prepare(&mut Some(growth)).map_err(Error::Pool)?;
        self.spending = InitialSpend::new().within(physical);
        Ok(Group {
            pool,
            id,
            receiver,
            physical,
            alignment,
            issuer: &self.spending,
            spending: None,
            closing: None,
            state: State::Prepared,
        })
    }
}

enum State {
    Prepared,
    Issued,
    Owned(Plot),
    Mapped(Option<MappedStorage<'static>>),
    Installed(GroupReceipt),
    Cancelling,
    Retiring(Option<allocator::Retired>),
    Refunding(allocator::ReturnReceipt),
    Acknowledging(allocator::ReturnReceipt),
    Returned,
    Closed,
}

/// The original owner keeps this position on every error. In particular an
/// issued Plot never goes back through lookup, even if mapping failed.
#[must_use]
pub struct Group<T: 'static> {
    pool: &'static Pool<'static, T>,
    id: GroupId,
    receiver: &'static AllocationConstruction,
    physical: PhysicalRange,
    alignment: Alignment,
    issuer: &'static InitialSpend,
    spending: Option<Handle>,
    closing: Option<Revoker>,
    state: State,
}

impl<T> Group<T> {
    /// # Safety
    /// The caller holds founding authority over this exact share and keeps
    /// this owner resident. A matching mapping must lend exclusive stable
    /// storage for this Plot through retirement. A mismatched range must
    /// be independently valid and safe to abandon without settlement.
    pub unsafe fn install(
        &mut self,
        allowance: &Allowance,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
        observations: &mut [LookupObservation],
    ) -> Result<&'static Pool<'static, T>, Error> {
        if let Some(spending) = self.spending {
            spending.check_origin(allowance)?;
        }
        if matches!(self.state, State::Prepared) {
            if self.spending.is_none() {
                unsafe {
                    self.issuer.publish_initial(
                        allowance,
                        self.physical.length(),
                        self.alignment,
                        Initial {
                            spending: &mut self.spending,
                            closing: &mut self.closing,
                        },
                        Fast,
                    )
                }?;
            }
            let spending = self.spending.ok_or(Error::Receiver)?;
            match self.receiver.reservation() {
                Ok(_) => {
                    spending.issue(self.receiver, Fast)?;
                }
                Err(allocator::Error::Receiver) => {
                    spending.allocate(
                        self.physical,
                        self.alignment,
                        self.receiver,
                        observations,
                        Fast,
                    )?;
                }
                Err(error) => return Err(error.into()),
            }
            self.state = State::Issued;
        }
        if matches!(self.state, State::Issued) {
            let mut plot = None;
            unsafe { self.receiver.take(&mut plot) }?;
            self.state = State::Owned(plot.expect("original issued Plot"));
        }
        if matches!(self.state, State::Owned(_)) {
            let mapping = unsafe { mapped(self.physical) };
            let State::Owned(plot) = core::mem::replace(&mut self.state, State::Issued) else {
                unreachable!()
            };
            match unsafe { MappedStorage::prepare(plot, mapping) } {
                Ok(material) => self.state = State::Mapped(Some(material)),
                Err((plot, _, reason)) => {
                    self.state = State::Owned(plot);
                    return Err(reason.into());
                }
            }
        }
        if let State::Mapped(material) = &mut self.state {
            let mut receipt = None;
            unsafe { self.pool.install_prepared(self.id, material, &mut receipt) }
                .map_err(Error::Pool)?;
            self.state = State::Installed(receipt.expect("installed group receipt"));
        }
        match self.state {
            State::Installed(_) => Ok(self.pool),
            _ => Err(Error::Receiver),
        }
    }

    /// # Safety
    /// All original uses, aliases and translation obligations must have
    /// departed. An issued but unpublished Plot uses its original Return.
    /// Keep this owner for retry until its receipt is acknowledged.
    pub unsafe fn finish(&mut self) -> Result<(), Error> {
        match &self.state {
            State::Closed => return Ok(()),
            State::Prepared => {
                self.receiver.shut()?;
                self.state = State::Cancelling;
            }
            State::Installed(receipt) => {
                self.pool.shut(self.id).map_err(Error::Pool)?;
                unsafe { self.pool.begin_return(self.id, Fast) }.map_err(Error::Pool)?;
                self.pool
                    .finish_return(self.id, Fast)
                    .map_err(Error::Pool)?;
                receipt.acknowledge(self.pool).map_err(Error::Pool)?;
                self.state = State::Returned;
            }
            State::Issued => {
                let mut plot = None;
                unsafe { self.receiver.take(&mut plot) }?;
                self.state = State::Owned(plot.expect("issued Plot"));
            }
            _ => {}
        }
        if matches!(self.state, State::Owned(_) | State::Mapped(_)) {
            let plot = match core::mem::replace(&mut self.state, State::Issued) {
                State::Owned(plot) => plot,
                State::Mapped(Some(material)) => material.into_parts().0,
                _ => unreachable!(),
            };
            self.state = State::Retiring(Some(unsafe { plot.retire() }));
        }
        if let State::Retiring(original) = &mut self.state {
            let mut receipt = None;
            let retired = original.take().expect("original retirement");
            if let Err((retired, reason)) = unsafe { retired.begin_return(&mut receipt) } {
                *original = Some(retired);
                return Err(reason.into());
            }
            self.state = State::Refunding(receipt.expect("original Return"));
        }
        if let State::Refunding(receipt) = &self.state {
            self.pool
                .discard_returned(self.id, receipt, Fast)
                .map_err(Error::Pool)?;
            let State::Refunding(receipt) = core::mem::replace(&mut self.state, State::Returned)
            else {
                unreachable!()
            };
            self.state = State::Acknowledging(receipt);
        }
        if let State::Acknowledging(receipt) = &self.state {
            receipt.acknowledge()?;
            self.state = State::Returned;
        }
        if matches!(self.state, State::Cancelling) {
            self.receiver.cancel(Fast)?;
            self.pool.discard_empty(self.id).map_err(Error::Pool)?;
            self.state = State::Returned;
        }
        if let Some(closing) = &self.closing {
            closing.revoke()?;
        }
        if let Some(spending) = self.spending {
            spending.release()?;
        }
        self.state = State::Closed;
        Ok(())
    }
}

type Records<P> = Stable<Pend<P>>;

pub struct PendStorage<P: 'static> {
    records: Storage<Records<P>>,
    edges: Storage<EdgeMaterial>,
    position: MaybeUninit<PendPool<P>>,
}

impl<P> PendStorage<P> {
    pub const fn new() -> Self {
        Self {
            records: Storage::new(),
            edges: Storage::new(),
            position: MaybeUninit::uninit(),
        }
    }
    pub fn prepare(
        &'static mut self,
        records: PhysicalRange,
        edges: PhysicalRange,
        alignment: Alignment,
    ) -> Result<Groups<P>, Error> {
        if records.overlaps(edges) {
            return Err(allocator::Error::Overlap.into());
        }
        Ok(Groups {
            records: self.records.prepare(records, alignment)?,
            edges: self.edges.prepare(edges, alignment)?,
            position: Some(&mut self.position),
        })
    }
}

/// Neither group is exposed as a Pend supply until both have been installed.
#[must_use]
pub struct Groups<P: 'static> {
    records: Group<Records<P>>,
    edges: Group<EdgeMaterial>,
    position: Option<&'static mut MaybeUninit<PendPool<P>>>,
}

impl<P: Copy + Send + Sync> Groups<P> {
    /// # Safety
    /// The caller meets Group::install's lifetime and authority contract for
    /// both disjoint ranges, keeping the same owners on a retry.
    pub unsafe fn install(
        &mut self,
        allowance: &Allowance,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
        observations: &mut [LookupObservation],
    ) -> Result<(&'static PendPool<P>, &'static Pool<'static, EdgeMaterial>), Error> {
        if self.position.is_none() {
            return Err(Error::Installed);
        }
        let records = unsafe { self.records.install(allowance, mapped, observations) }?;
        let edges = unsafe { self.edges.install(allowance, mapped, observations) }?;
        let position = self.position.take().ok_or(Error::Installed)?;
        Ok((position.write(PendPool::new(records, edges)), edges))
    }
}
impl<P> Groups<P> {
    /// # Safety
    /// All Pend and Edge uses have departed and both groups meet Group::finish.
    pub unsafe fn finish(&mut self) -> Result<(), Error> {
        unsafe {
            self.records.finish()?;
            self.edges.finish()
        }
    }
}

/// Resident receivers for the original Pend records and their edges.
pub(super) struct Pair<P: 'static> {
    storage: PendStorage<P>,
    owner: MaybeUninit<Groups<P>>,
}
impl<P: Copy + Send + Sync> Pair<P> {
    pub(super) const fn new() -> Self {
        Self {
            storage: PendStorage::new(),
            owner: MaybeUninit::uninit(),
        }
    }
    pub(super) unsafe fn install(
        &'static mut self,
        allowance: &Allowance,
        physical: PhysicalRange,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    ) -> Result<&'static PendPool<P>, Error> {
        use metal::{memory::mmu::internal::PAGE_BYTES, model::ByteLength};
        let split = physical
            .start()
            .advance(ByteLength::new(PAGE_BYTES))
            .ok_or(allocator::Error::Range)?;
        let (records, edges) = physical.split(split).ok_or(allocator::Error::Range)?;
        let groups = self.owner.write(self.storage.prepare(
            records,
            edges,
            Alignment::new(PAGE_BYTES).unwrap(),
        )?);
        let (pool, _) =
            unsafe { groups.install(allowance, mapped, &mut [LookupObservation::EMPTY; 3]) }?;
        Ok(pool)
    }
}
