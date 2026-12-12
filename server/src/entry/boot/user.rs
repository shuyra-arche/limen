//! One independently owned executable address space. The original Nest,
//! grant and native control survive both parking and actual withdrawal.
use super::{KernelCandidate, KernelRoot, KernelStorage};
use crate::{
    basis::{
        cage::{CageOwner, CageStorage},
        cell::table::CellPage,
        nest::{DeckPermit, Error, NestClose, Qualification},
        pend::PendPool,
    },
    cross::custody::internal::Source,
    utils::sync::treaty::TurnMode::Fast,
};
use core::mem::MaybeUninit;
use metal::{
    memory::mmu::{
        internal::{
            InternalFormat, OwnedTable, Usage,
            layout::{Path, link},
            map_user_leaf,
        },
        table::TableId,
        treaty::{LeafAccess, LocalContext},
    },
    model::{InternalAddress, PhysicalAddress},
};

pub type Node = (&'static OwnedTable<CellPage>, TableId);
pub type Resident = Usage<'static, 'static, CellPage>;

/// Build the precharged private path for a compact executable. All of its
/// leaves must fit one base table. No unfilled prefix becomes a mapping.
///
/// # Safety
/// Own every backing page with the requested permissions through withdrawal.
/// The supplier hands off exclusive, initialized CellPage nodes at each level.
pub unsafe fn user_tree<const N: usize>(
    format: InternalFormat,
    leaves: &[(usize, usize, LeafAccess)],
    mut supply: impl FnMut(usize, u64) -> Node,
) -> Node {
    let path = Path::new(format, InternalAddress::new(leaves[0].0 as u64)).unwrap();
    assert_eq!(path.indices().len(), N);
    for &(va, pa, _) in leaves {
        assert_eq!((va | pa) & 4095, 0);
        assert_eq!(
            Path::new(format, InternalAddress::new(va as u64))
                .unwrap()
                .base(0),
            path.base(0)
        );
    }
    let nodes: [_; N] = core::array::from_fn(|level| {
        let base = path.base(level).unwrap();
        let (table, id) = supply(level, base);
        (base, table, id)
    });
    let (_, leaf, id) = nodes[0];
    for &(va, pa, access) in leaves {
        let index = Path::new(format, InternalAddress::new(va as u64))
            .unwrap()
            .indices()[0];
        unsafe {
            map_user_leaf(
                leaf,
                id,
                index,
                PhysicalAddress::new(pa as u64),
                access,
                Fast,
            )
        }
        .unwrap();
    }
    let (_, table, id) = nodes[N - 1];
    assert_eq!(link(format, nodes.into_iter(), Fast).unwrap(), id);
    (table, id)
}

pub struct UserStorage {
    control: MaybeUninit<LocalContext<'static>>,
    storage: KernelStorage<1, 1, 1, 1>,
    cage: CageStorage,
    owner: MaybeUninit<CageOwner>,
    close: NestClose,
    qualification: Qualification,
    source: MaybeUninit<Source>,
    root: MaybeUninit<KernelRoot>,
    publication: MaybeUninit<UserPublication>,
}
impl UserStorage {
    pub const fn new() -> Self {
        Self {
            control: MaybeUninit::uninit(),
            storage: KernelStorage::new(),
            cage: CageStorage::new(),
            owner: MaybeUninit::uninit(),
            close: NestClose::new(),
            qualification: Qualification::new(),
            source: MaybeUninit::uninit(),
            root: MaybeUninit::uninit(),
            publication: MaybeUninit::uninit(),
        }
    }

    /// Bind all storage before the first native effect. Rejected publication
    /// never moves a live Usage onto the caller's stack.
    pub fn prepare(
        &'static mut self,
        control: LocalContext<'static>,
        prepare: impl FnOnce(&'static mut LocalContext<'static>) -> Resident,
    ) -> Result<&'static mut UserPublication, Error> {
        let candidate = self.storage.prepare(&self.close)?;
        let owner = self.owner.write(self.cage.create()?);
        let source = self.source.write(Source::new(&self.qualification));
        Ok(self.publication.write(UserPublication {
            candidate,
            owner,
            source,
            active: Some(prepare(self.control.write(control))),
            phase: Publication::Prepared,
            position: Some(&mut self.root),
            root: None,
        }))
    }
}
#[derive(Clone, Copy)]
enum Publication {
    Prepared,
    Installing,
    Installed,
    Pausing,
    Withdrawing,
    Closing,
    Draining,
    Cancelled,
    Delivered,
}

#[must_use]
pub struct UserPublication {
    candidate: KernelCandidate<1>,
    owner: &'static CageOwner,
    source: &'static Source,
    active: Option<Resident>,
    phase: Publication,
    position: Option<&'static mut MaybeUninit<KernelRoot>>,
    root: Option<&'static mut KernelRoot>,
}
impl UserPublication {
    /// # Safety
    /// Keep both switch paths and exclusive local control through retries.
    /// An exhausted pool may be replaced before a successful issue.
    #[inline(never)]
    pub unsafe fn publish(
        &mut self,
        pool: &'static PendPool<DeckPermit>,
    ) -> Result<&'static mut KernelRoot, Error> {
        use Publication::*;
        match self.phase {
            Prepared | Installing => {
                self.phase = Installing;
                unsafe { self.active.as_mut().ok_or(Error::State)?.install() }
                    .map_err(Error::Switch)?;
                self.phase = Installed;
            }
            Installed | Pausing => (),
            _ => return Err(Error::Gone),
        }
        if matches!(self.phase, Installed) {
            let mut root =
                self.candidate
                    .publish(&mut self.active, self.source, self.owner, pool, Fast)?;
            root.directory = Some(self.owner);
            self.root = Some(self.position.take().ok_or(Error::State)?.write(root));
            self.phase = Pausing;
        }
        unsafe {
            self.root
                .as_mut()
                .ok_or(Error::State)?
                .custody
                .pause_local()
        }?;
        self.phase = Delivered;
        self.root.take().ok_or(Error::State)
    }

    /// Withdraw an unpublished attempt. Once publication succeeds, the only
    /// remaining duty is to complete pause and deliver the original owner.
    /// # Safety
    /// Maintain the same exclusive install and return paths as publish.
    pub unsafe fn cancel(&mut self) -> Result<bool, Error> {
        use crate::basis::cage::CloseProgress;
        use Publication::*;
        use metal::memory::mmu::table::TableProgress;
        self.phase = match self.phase {
            Prepared => {
                self.active
                    .as_mut()
                    .ok_or(Error::State)?
                    .finish(Fast)
                    .map_err(Error::Table)?;
                Closing
            }
            Installing => {
                unsafe { self.active.as_mut().ok_or(Error::State)?.install() }
                    .map_err(Error::Switch)?;
                Withdrawing
            }
            Installed | Withdrawing => {
                self.phase = Withdrawing;
                let usage = self.active.as_mut().ok_or(Error::State)?;
                if unsafe { usage.advance_retirement(Fast) }? == TableProgress::Complete {
                    Closing
                } else {
                    Withdrawing
                }
            }
            Closing => {
                self.owner.begin_close()?;
                Draining
            }
            Draining => {
                if self.owner.advance_close(Fast)? == CloseProgress::Retired {
                    Cancelled
                } else {
                    Draining
                }
            }
            Cancelled => Cancelled,
            Pausing | Delivered => return Err(Error::Gone),
        };
        Ok(matches!(self.phase, Cancelled))
    }
}
impl Default for UserStorage {
    fn default() -> Self {
        Self::new()
    }
}
