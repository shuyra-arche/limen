//! Permanent backing for one Kernel Nest. Native control and root installation
//! stay with the machine owner until joint publication actually succeeds.
use crate::{
    basis::{
        cage::{CageOwner, Published},
        cell::table::CellPage,
        nest::{
            DeckClose, DeckPermit, DeckPublication, DeckStorage, Error, LinkStorage, MemoStorage,
            Nest, NestClose, NestDestination, NestOwner, SpanStorage, ViewStorage,
        },
        pend::{BranchRevoker, HoldingAccess, HoldingSlot, PendPool, RootSupply},
    },
    cross::custody::internal::{Custody, Effects, Source},
    utils::sync::treaty::TurnMode,
};
use core::mem::MaybeUninit;
use metal::memory::mmu::internal::Usage;

pub struct KernelStorage<const S: usize, const M: usize, const V: usize, const E: usize> {
    spans: SpanStorage<S>,
    mappings: MemoStorage<M>,
    views: ViewStorage<V>,
    decks: DeckStorage<1>,
    links: LinkStorage<1>,
    effects: Effects<E>,
    nest: MaybeUninit<Nest>,
    holding: HoldingSlot<DeckPermit>,
    deck: DeckClose,
}

impl<const S: usize, const M: usize, const V: usize, const E: usize> KernelStorage<S, M, V, E> {
    pub const fn new() -> Self {
        Self {
            spans: SpanStorage::new(),
            mappings: MemoStorage::new(),
            views: ViewStorage::new(),
            decks: DeckStorage::new(),
            links: LinkStorage::new(),
            effects: Effects::new(),
            nest: MaybeUninit::uninit(),
            holding: HoldingSlot::new(),
            deck: DeckClose::new(),
        }
    }

    pub fn prepare(
        &'static mut self,
        close: &'static NestClose,
    ) -> Result<KernelCandidate<E>, Error> {
        let nest = self.nest.write(Nest::new(
            &mut self.spans,
            &mut self.mappings,
            &mut self.views,
            &mut self.decks,
            &mut self.links,
        )?);

        Ok(KernelCandidate {
            nest,
            effects: Some(&mut self.effects),
            close,
            deck: &self.deck,
            holding: &self.holding,
        })
    }
}
impl<const S: usize, const M: usize, const V: usize, const E: usize> Default
    for KernelStorage<S, M, V, E>
{
    fn default() -> Self {
        Self::new()
    }
}

pub struct KernelCandidate<const E: usize> {
    nest: &'static Nest,
    effects: Option<&'static mut Effects<E>>,
    close: &'static NestClose,
    deck: &'static DeckClose,
    holding: &'static HoldingSlot<DeckPermit>,
}

/// The image retains all four outcomes even when it only needs the Binding.
#[must_use]
pub struct KernelRoot {
    pub custody: Custody<'static, 'static>,
    pub permit: HoldingAccess<DeckPermit>,
    pub revoker: BranchRevoker,
    pub owner: Published<NestOwner>,
}

type Installed = Usage<'static, 'static, CellPage>;
impl<const E: usize> KernelCandidate<E> {
    /// On rejection both the installed root and effect storage remain
    /// in their original receivers. A successful issue consumes both.
    pub fn publish(
        &mut self,
        installed: &mut Option<Installed>,
        source: &'static Source,
        cage: &CageOwner,
        pool: &'static PendPool<DeckPermit>,
        mode: TurnMode,
    ) -> Result<KernelRoot, Error> {
        if self.effects.is_none() {
            return Err(Error::Busy);
        }
        let root = installed.take().ok_or(Error::Busy)?;
        let effects = self.effects.take().expect("unused candidate");
        let destination = NestDestination::new(cage.directory(), self.close);
        let publication = DeckPublication::new(RootSupply::new(pool, self.holding), self.deck);
        match self
            .nest
            .publish(destination, root, effects, source, publication, mode)
        {
            Ok((custody, permit, revoker, owner)) => Ok(KernelRoot {
                custody,
                permit,
                revoker,
                owner,
            }),
            Err((root, effects, reason)) => {
                *installed = Some(root);
                self.effects = Some(effects);
                Err(reason)
            }
        }
    }
}
