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
    close: &'static NestClose,
    deck: &'static DeckClose,
    pool: &'static PendPool<DeckPermit>,
    pub(super) directory: Option<&'static CageOwner>,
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
                close: self.close,
                deck: self.deck,
                pool,
                directory: None,
            }),
            Err((root, effects, reason)) => {
                *installed = Some(root);
                self.effects = Some(effects);
                Err(reason)
            }
        }
    }
}

impl KernelRoot {
    /// # Safety
    /// A paused private installation, without remaining executions, in the
    /// exclusive custody of the original processor on its mapped Minor.
    #[inline(never)]
    pub unsafe fn retire_user(&mut self) {
        use crate::basis::{
            cage::{CloseProgress, ObjectProgress},
            nest::Progress,
            pend::{RecordCursor, RecordDiscovery},
        };
        use TurnMode::Fast;
        let directory = self.directory.take().expect("independent User directory");
        let id = self.custody.context();
        let nest = self.custody.nest();
        self.revoker.revoke().unwrap();
        self.permit.release().unwrap();
        self.owner.revoke(Fast).unwrap();
        assert!((0..32).any(|_| self.owner.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        loop {
            match self
                .owner
                .discover_root(self.pool, &mut cursor, 64)
                .unwrap()
            {
                RecordDiscovery::Found(record) => record.reclaim(Fast).unwrap(),
                RecordDiscovery::More => (),
                RecordDiscovery::End => break,
            }
        }
        let returned = self.close.returned().unwrap().unwrap();
        let owner = returned.take().unwrap();
        assert_eq!(owner.id(), id.nest());
        unsafe { self.custody.resume_local() }.unwrap();
        self.custody.begin_delete().unwrap();
        self.custody.begin_drain().unwrap();
        while unsafe { self.custody.advance_retirement() }.unwrap() != Progress::Retired {}
        self.deck.acknowledge(nest, id, Fast).unwrap();
        owner.acknowledge(Fast).unwrap();
        returned.retire(Fast).unwrap();
        directory.begin_close().unwrap();
        assert!((0..64).any(|_| directory.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
}
