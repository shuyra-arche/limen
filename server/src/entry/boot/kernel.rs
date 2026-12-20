//! Permanent backing for one Kernel Nest. Native control and root installation
//! stay with the machine owner until joint publication actually succeeds.
use crate::{
    basis::{
        cage::{CageOwner, Published},
        mapping::{
            DeckClose, DeckPermit, DeckPublication, DeckStorage, Error, LinkStorage, MemoStorage,
            NestClose, NestDestination, NestOwner, NestStorage, SpanStorage, ViewStorage,
        },
        material::table::CellPage,
        pend::{BranchRevoker, HoldingAccess, HoldingSlot, PendPool, RootSupply},
    },
    cross::custody::internal::{Custody, Effects, Source},
    utils::sync::treaty::TurnMode,
};
use core::mem::MaybeUninit;
use metal::memory::mmu::internal::Usage;

pub struct KernelStorage<const S: usize, const M: usize, const V: usize, const E: usize> {
    spans: SpanStorage<S>,
    memos: MemoStorage<M>,
    views: ViewStorage<V>,
    decks: DeckStorage<1>,
    links: LinkStorage<1>,
    effects: Effects<E>,
    nest: MaybeUninit<NestStorage>,
    holding: HoldingSlot<DeckPermit>,
    deck: DeckClose,
}

impl<const S: usize, const M: usize, const V: usize, const E: usize> KernelStorage<S, M, V, E> {
    pub const fn new() -> Self {
        Self {
            spans: SpanStorage::new(),
            memos: MemoStorage::new(),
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
        let nest = self.nest.write(NestStorage::new(
            &mut self.spans,
            &mut self.memos,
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
    nest: &'static NestStorage,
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
    withdrawal: Withdrawal,
    records: crate::basis::pend::RecordCursor,
    returned: Option<NestOwner>,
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
                withdrawal: Withdrawal::Confirm,
                records: Default::default(),
                returned: None,
            }),
            Err((root, effects, reason)) => {
                *installed = Some(root);
                self.effects = Some(effects);
                Err(reason)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Withdrawal {
    Confirm,
    Grant,
    Holding,
    Publication,
    Detach,
    Records,
    Take,
    Validate,
    Delete,
    Drain,
    Tree,
    Deck,
    Nest,
    Slot,
    Directory,
    Closing,
    Done,
}

impl KernelRoot {
    /// Advance the original duty. A refusal leaves the next unpaid step here.
    /// # Safety
    /// Start with a paused private installation after the last execution.
    /// Keep the original owner on the same processor. Confirm final pause
    /// before any logical step. Subsequent steps issue no local root switch.
    #[inline(never)]
    pub unsafe fn retire_user(&mut self) -> Result<bool, Error> {
        use crate::basis::{
            cage::{CloseProgress, ObjectProgress},
            mapping::Progress,
            pend::{RecordCursor, RecordDiscovery},
        };
        use TurnMode::Fast;
        use Withdrawal::*;
        let directory = self.directory.ok_or(Error::Scope)?;
        let id = self.custody.deck();
        let nest = self.custody.nest();
        self.withdrawal = match self.withdrawal {
            Confirm => {
                unsafe { self.custody.payload.root.finish_pause() }.map_err(Error::Switch)?;
                Grant
            }
            Grant => {
                self.revoker.revoke().map_err(Error::Pend)?;
                Holding
            }
            Holding => {
                self.permit.release().map_err(Error::Pend)?;
                Publication
            }
            Publication => {
                self.owner.revoke(Fast)?;
                Detach
            }
            Detach => match self.owner.advance(Fast)? {
                ObjectProgress::Detached => Records,
                ObjectProgress::Pending => Detach,
                ObjectProgress::AwaitUse(_) => {
                    return Err(Error::Cage(crate::basis::cage::Error::Pending));
                }
            },
            Records => match self.owner.discover_root(self.pool, &mut self.records, 64)? {
                RecordDiscovery::Found(record) => {
                    self.records = RecordCursor::default();
                    record.reclaim(Fast).map_err(Error::Pend)?;
                    Records
                }
                RecordDiscovery::More => Records,
                RecordDiscovery::End => Take,
            },
            Take => {
                self.returned = Some(self.close.returned()?.ok_or(Error::Busy)?.take()?);
                Validate
            }
            Validate => {
                if self.returned.as_ref().ok_or(Error::State)?.id() != id.nest() {
                    return Err(Error::Gone);
                }
                Delete
            }
            Delete => {
                self.custody.begin_delete()?;
                Drain
            }
            Drain => {
                self.custody.begin_drain()?;
                Tree
            }
            Tree => {
                if unsafe { self.custody.advance_retirement() }? == Progress::Retired {
                    Deck
                } else {
                    Tree
                }
            }
            Deck => {
                self.deck.acknowledge(nest, id, Fast)?;
                Nest
            }
            Nest => {
                self.returned
                    .as_ref()
                    .ok_or(Error::State)?
                    .acknowledge(Fast)?;
                Slot
            }
            Slot => {
                self.close.returned()?.ok_or(Error::Busy)?.retire(Fast)?;
                Directory
            }
            Directory => {
                directory.begin_close()?;
                Closing
            }
            Closing => {
                if directory.advance_close(Fast)? == CloseProgress::Retired {
                    Done
                } else {
                    Closing
                }
            }
            Done => Done,
        };
        Ok(matches!(self.withdrawal, Done))
    }
}
