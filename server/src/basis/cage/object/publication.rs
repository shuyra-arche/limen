//! Joint publication through the directory, authorization root and custody.
use super::super::{CageId, CageStorage};
use super::{
    CageLocator, CageOwner, Directory, DirectoryAppointment, Entry, Error, ObjectSlot, PrivateCage,
    Published, ReturnCustody,
};
use crate::basis::qualification::Issue;
use crate::{
    basis::pend::{RootRef, RootSupply},
    utils::identity::treaty::Location,
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());
pub(in crate::basis) struct PublicationSeal(());

/// Independent issuance needs the exact publication and the source
/// selected by its owner. Possessing a management publication alone
/// (e.g. from Unit founding) must never grant issuance. Only the sealed
/// permit family can bind or read the source. This relation is linear.
pub struct Issuer<Authority, Permit, Source = ()> {
    authority: Authority,
    source: Source,
    permit: core::marker::PhantomData<fn(Permit) -> Permit>,
}

impl<Authority, Permit, Source: Copy> Issuer<Authority, Permit, Source> {
    pub(in crate::basis) fn source(&self, _: impl Issue<Permit>) -> Source {
        self.source
    }
}

impl<T: 'static> Published<T> {
    pub(in crate::basis) fn into_issuer<Permit, Source>(
        self,
        source: Source,
        _: impl Issue<Permit>,
    ) -> Issuer<Self, Permit, Source> {
        Issuer {
            authority: self,
            source,
            permit: core::marker::PhantomData,
        }
    }

    /// The publisher keeps management. Only the exact original root
    /// accompanies the separately delegated issuance qualification.
    pub(in crate::basis) fn root_issuer<Permit, Source>(
        &self,
        source: Source,
        _: impl Issue<Permit>,
    ) -> Issuer<RootRef, Permit, Source> {
        Issuer {
            authority: self.origin(),
            source,
            permit: core::marker::PhantomData,
        }
    }
}

impl<T: 'static, Permit, Source> Issuer<Published<T>, Permit, Source> {
    pub fn publication(&self) -> &Published<T> {
        &self.authority
    }
}

impl<Permit, Source> Issuer<RootRef, Permit, Source> {
    pub(in crate::basis) fn origin(&self, _: impl Issue<Permit>) -> RootRef {
        self.authority
    }
}

impl<S: ?Sized> Location<S> {
    pub(super) fn origin(self) -> RootRef
    where
        S: ReturnCustody,
    {
        self.storage
            .origin()
            .original(self.generation, PublicationSeal(()))
    }
}

impl Directory<'_> {
    pub(in crate::basis) fn appoint(self) -> DirectoryAppointment {
        DirectoryAppointment {
            home: self.home,
            authority: self.authority.copied(),
        }
    }
}

impl DirectoryAppointment {
    pub(in crate::basis) fn directory(&self) -> Directory<'_> {
        Directory {
            home: self.home,
            authority: self.authority.as_ref(),
        }
    }
}

impl CageOwner {
    pub fn directory(&self) -> Directory<'_> {
        Directory {
            home: self.reference(),
            authority: None,
        }
    }
}

impl Published<CageOwner> {
    pub fn directory(&self) -> Result<Directory<'_>, Error> {
        Ok(Directory {
            home: self.reference()?,
            authority: Some(&self.position),
        })
    }
}

impl<T: Send + 'static> ObjectSlot<T> {
    pub(in crate::basis) fn plan_publication(
        &'static self,
        destination: Directory<'_>,
        plan: &mut TurnPlan<'_, '_>,
    ) {
        destination.home.plan(plan);
        if let Some(authority) = destination.authority {
            authority.origin().plan(plan);
        }
        self.plan(plan);
        self.origin().plan(plan);
    }

    pub(in crate::basis) fn check_publication(
        &self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        roots: usize,
    ) -> Result<usize, Error> {
        if let Some(authority) = destination.authority {
            authority
                .origin()
                .check_distribution(held)
                .map_err(Error::from)?;
        }
        let home = destination.home;
        let directory = home.locked(held)?;
        directory.check_open()?;
        let index = directory
            .objects
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        if !self.custody_vacant(held) {
            return Err(Error::Installed);
        }
        self.origin().check_capacity(held, roots)?;
        Ok(index)
    }

    /// Reserve all directory and RootRef capacity before the domain constructor
    /// consumes its private material. The commit keeps the same protection.
    pub(in crate::basis) fn publish_with<E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        construct: impl FnOnce(&mut TurnAccess<'_>) -> Result<T, E>,
    ) -> Result<Published<T>, E> {
        self.publish_with_receipt(destination, held, |held, _| {
            construct(held).map(|value| (value, ()))
        })
        .map(|(published, ())| published)
    }

    pub(in crate::basis) fn publish_with_receipt<R, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        construct: impl FnOnce(&mut TurnAccess<'_>, RootRef) -> Result<(T, R), E>,
    ) -> Result<(Published<T>, R), E> {
        self.publish_object(destination, held, 0, construct)
    }

    /// The original constructor appoints both object construction and the
    /// entire preflighted founding group. No partial group result can escape.
    pub(in crate::basis) fn publish_group<'held, Permit, R, O, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'held>,
        grants: usize,
        prepare: impl FnOnce(&mut TurnAccess<'held>, RootRef) -> Result<R, E>,
        complete: impl FnOnce(
            &mut TurnAccess<'held>,
            &mut crate::basis::pend::Founding<Permit>,
            RootRef,
            R,
        ) -> (T, O),
        _seal: impl crate::basis::qualification::Founding<T, Permit>,
    ) -> Result<(Published<T>, O), E>
    where
        Permit: Copy + Send + Sync + 'static,
    {
        let index = self.check_publication(destination, held, grants)?;
        let home = destination.home;
        let candidate = self.origin().candidate(held).map_err(Error::from)?;
        let prepared = prepare(held, candidate)?;
        let origin = self
            .origin()
            .publish(
                held,
                &home.position.storage.distribution,
                home.position.generation,
            )
            .expect("preflighted Root");
        assert!(origin == candidate);
        let (object, result) = origin.found(held, grants, PublicationSeal(()), |held, group| {
            complete(held, group, origin, prepared)
        });
        Ok((
            self.install_publication(held, home, index, origin, object),
            result,
        ))
    }

    fn publish_object<R, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        grants: usize,
        construct: impl FnOnce(&mut TurnAccess<'_>, RootRef) -> Result<(T, R), E>,
    ) -> Result<(Published<T>, R), E> {
        let index = self.check_publication(destination, held, grants)?;
        let home = destination.home;
        let candidate = self.origin().candidate(held).map_err(Error::from)?;
        let (object, receipt) = construct(held, candidate)?;
        let origin = self
            .origin()
            .publish(
                held,
                &home.position.storage.distribution,
                home.position.generation,
            )
            .expect("preflighted Root");
        assert!(origin == candidate);
        Ok((
            self.install_publication(held, home, index, origin, object),
            receipt,
        ))
    }

    fn install_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
        home: CageLocator,
        index: usize,
        origin: RootRef,
        object: T,
    ) -> Published<T> {
        let generation = self
            .origin()
            .local(origin)
            .expect("original publication slot");
        self.reside(held, generation, object);
        home.locked(held)
            .expect("protected directory")
            .objects
            .entries[index] = Some(Entry {
            storage: self,
            generation,
        });
        Published {
            home,
            position: Location {
                storage: self,
                generation,
            },
        }
    }
}

impl Directory<'_> {
    /// Transfer an already constructed private child. A rejected or contended
    /// publication returns the original child with the same identity.
    pub fn publish_private(
        self,
        child: PrivateCage,
        slot: &'static ObjectSlot<CageOwner>,
        mode: TurnMode,
    ) -> Result<Published<CageOwner>, (PrivateCage, Error)> {
        let reference = child.0.reference();
        let mut child = Some(child);
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        reference.plan(&mut plan);
        slot.plan_publication(self, &mut plan);
        let result = plan.acquire(mode, |held| {
            slot.publish_with(self, held, |held| {
                reference.locked(held)?.check_open()?;
                Ok(child.take().expect("original private child").into_owner())
            })
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (child.expect("unpublished private child"), error))
    }

    /// Construct a fresh child directly in the parent's directory. All three
    /// positions are supplied in advance. The slot owns the return capacity.
    pub fn publish_cage(
        self,
        storage: &'static CageStorage,
        slot: &'static ObjectSlot<CageOwner>,
        mode: TurnMode,
    ) -> Result<Published<CageOwner>, Error> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        slot.plan_publication(self, &mut plan);
        plan.include(&storage.state);
        plan.acquire(mode, |held| {
            slot.publish_with(self, held, |held| {
                let child = held.access(&storage.state).ok_or(Error::Protection)?;
                storage.initialize_open(child)
            })
        })?
    }
}

impl Published<CageOwner> {
    /// A live holding for this Cage identity grants BIND. Issuance and
    /// derivation are sealed here. The identity alone grants no authority.
    /// A resulting Unit binding lasts independently through its Ended commit.
    pub fn issue_bind(
        &self,
        supply: RootSupply<CageId>,
        mode: TurnMode,
    ) -> Result<
        (
            crate::basis::pend::HoldingAccess<CageId>,
            crate::basis::pend::BranchRevoker,
        ),
        Error,
    > {
        let child = self.reference()?;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.origin().plan(&mut plan);
        child.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            child.locked(held)?.check_open()?;
            Ok(supply.issue(held, self.origin(), child.id(), IssueSeal(()), |_, _| {})?)
        })?
    }
}
