//! Independent original roots keep their own offer and retirement duties.
use super::{
    Source,
    link::{Binding, Residence, SourcePosition},
};
use {
    crate::{
        basis::{
            cell::table::CellPage,
            nest::{DeckId, Error, Phase, Progress, Qualification},
        },
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::memory::mmu::{
        internal::{QualifiedRoot, RootRetirement},
        table::TableProgress,
    },
};

pub struct OriginalRoot {
    phase: RootPhase,
    qualification: &'static Qualification,
}
enum RootPhase {
    Frozen(QualifiedRoot<CellPage>),
    Offered(SourcePosition),
    Retiring(RootRetirement<CellPage>),
    Retired,
}
pub type RootCustody = super::super::Custody<OriginalRoot>;

impl OriginalRoot {
    pub(super) fn frozen(
        root: QualifiedRoot<CellPage>,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            phase: RootPhase::Frozen(root),
            qualification,
        }
    }
}
impl RootCustody {
    pub fn offer(&mut self, processor: usize, source: &'static Source) -> Result<(), Error> {
        if !core::ptr::eq(source.qualification(), self.payload.qualification) {
            return Err(Error::Scope);
        }
        let locator = self.locator();
        let logical = self.binding();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(locator.state()).expect("Nest");
        source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            let original = source.prepare(held, logical)?;
            let state = held.access(locator.state()).expect("Nest");
            let deck = self.checked_deck(state)?;
            if state.nest(locator.id())?.phase != Phase::Living || deck.phase() != Phase::Living {
                return Err(Error::Shut);
            }
            if !matches!(self.payload.phase, RootPhase::Frozen(_)) {
                return Err(Error::Busy);
            }
            let RootPhase::Frozen(tree) = core::mem::replace(
                &mut self.payload.phase,
                RootPhase::Offered(original.position()),
            ) else {
                unreachable!()
            };
            original.publish(held, Residence::Offered { processor, tree });
            Ok(())
        })?
    }
    pub fn observe_use(&self) -> Result<Option<super::Use>, Error> {
        match self.payload.phase {
            RootPhase::Offered(source) => Binding::new(self.binding(), source).observe().map(Some),
            _ => Ok(None),
        }
    }

    /// Receive the same root after its original local use has returned.
    /// The Deck and its grants remain unchanged. A subsequent offer creates
    /// a new source association instead of reopening the returned one.
    pub fn collect_returned(&mut self) -> Result<(), Error> {
        let RootPhase::Offered(original) = self.payload.phase else {
            return Err(Error::State);
        };
        let locator = self.locator();
        let id = self.deck();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        let original = Binding::new(self.binding(), original);
        original.plan(&mut plan)?;
        let root = plan.acquire(TurnMode::Fast, |held| {
            let state = held.access(locator.state()).expect("Nest");
            self.check(state)?;
            if state.deck_links(id)?.next().is_some() {
                return Err(Error::Busy);
            }
            let source = original.state(held)?;
            if !matches!(source.residence, Residence::Returned(_)) {
                return Err(Error::Busy);
            }
            let Residence::Returned(root) = original.take(held) else {
                unreachable!("original returned tree");
            };
            Ok(root)
        })??;
        self.payload.phase = RootPhase::Frozen(root);
        Ok(())
    }

    pub fn observe_deck(&self, id: DeckId) -> Result<super::super::RootObservation, Error> {
        if id != self.deck() {
            return Err(Error::Scope);
        }
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        let locator = self.locator();
        if let RootPhase::Offered(original) = self.payload.phase {
            Binding::new(self.binding(), original).plan(&mut plan)?;
        } else {
            plan.insert(locator.state()).expect("Nest");
        }
        plan.acquire(TurnMode::Fast, |held| {
            let state = held.access(locator.state()).expect("Nest");
            let phase = self.checked_deck(state)?.phase();
            let root = match &self.payload.phase {
                RootPhase::Frozen(root) => Some(root.id()),
                RootPhase::Retiring(retirement) => retirement.root_id(),
                RootPhase::Retired => None,
                RootPhase::Offered(original) => match &Binding::new(self.binding(), *original)
                    .state(held)?
                    .residence
                {
                    Residence::Offered { tree, .. } | Residence::Returned(tree) => Some(tree.id()),
                    _ => return Err(Error::Busy),
                },
            };
            Ok(super::super::RootObservation { phase, root })
        })?
    }
    pub fn shut(&self) -> Result<(), Error> {
        self.locator().slot.close_deck(self.deck())
    }
    pub fn advance_retirement(&mut self) -> Result<Progress, Error> {
        if matches!(self.payload.phase, RootPhase::Retired) {
            return Ok(Progress::Retired);
        }
        let locator = self.locator();
        let id = self.deck();
        let position = self.position();
        if locator
            .state()
            .acquire(|state| state.begin_deck_retirement(id))??
            != Phase::Draining
        {
            return Ok(Progress::Pending);
        }
        let logical = self.binding();
        match &mut self.payload.phase {
            RootPhase::Offered(original) => {
                let original = Binding::new(logical, *original);
                let mut space = TurnWorkspace::<3>::new();
                let mut plan = space.plan();
                original.plan(&mut plan)?;
                let returned = plan.acquire(TurnMode::Fast, |held| {
                    held.access(locator.state())
                        .expect("Nest")
                        .deck(id)?
                        .check_custody(position)?;
                    let residence = &original.state(held)?.residence;
                    if !matches!(
                        residence,
                        Residence::Offered { .. } | Residence::Returned(_)
                    ) {
                        return Ok(None);
                    }
                    let tree = match original.take(held) {
                        Residence::Offered { tree, .. } | Residence::Returned(tree) => tree,
                        _ => unreachable!(),
                    };
                    Ok::<_, Error>(Some(tree))
                })??;
                if let Some(root) = returned {
                    self.payload.phase = RootPhase::Frozen(root)
                }
                Ok(Progress::Pending)
            }
            RootPhase::Frozen(_) => {
                let RootPhase::Frozen(root) =
                    core::mem::replace(&mut self.payload.phase, RootPhase::Retired)
                else {
                    unreachable!()
                };
                match root.begin_retirement(TurnMode::Fast) {
                    Ok(retirement) => {
                        self.payload.phase = RootPhase::Retiring(retirement);
                        Ok(Progress::Pending)
                    }
                    Err((root, error)) => {
                        self.payload.phase = RootPhase::Frozen(root);
                        Err(Error::Table(error))
                    }
                }
            }
            RootPhase::Retiring(retirement) => {
                if retirement.advance(TurnMode::Fast).map_err(Error::Table)?
                    == TableProgress::Pending
                {
                    return Ok(Progress::Pending);
                }
                locator
                    .state()
                    .acquire(|state| state.finish_deck_custody(id, position))??;
                self.payload.phase = RootPhase::Retired;
                Ok(Progress::Retired)
            }
            RootPhase::Retired => Ok(Progress::Retired),
        }
    }
}
