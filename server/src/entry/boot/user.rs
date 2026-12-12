//! One independently owned executable address space. The original Nest,
//! grant and native control survive both parking and actual withdrawal.
use super::{KernelRoot, KernelStorage};
use crate::{
    basis::{
        cage::{CageOwner, CageStorage},
        cell::table::CellPage,
        nest::{DeckPermit, NestClose, Qualification},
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
        }
    }

    /// # Safety
    /// The original local processor is exclusive. Supply a frozen root
    /// preserving all live supervisor accesses, including the return path.
    #[inline(never)]
    pub unsafe fn publish(
        &'static mut self,
        control: LocalContext<'static>,
        pool: &'static PendPool<DeckPermit>,
        prepare: impl FnOnce(&'static mut LocalContext<'static>) -> Resident,
    ) -> &'static mut KernelRoot {
        let mut candidate = self.storage.prepare(&self.close).unwrap();
        let owner = self.owner.write(self.cage.create().unwrap());
        let source = self.source.write(Source::new(&self.qualification));
        let mut usage = prepare(self.control.write(control));
        unsafe { usage.install() }.unwrap();
        let mut active = Some(usage);
        let root = self.root.write(
            candidate
                .publish(&mut active, source, owner, pool, Fast)
                .unwrap(),
        );
        root.directory = Some(owner);
        unsafe { root.custody.pause_local() }.unwrap();
        root
    }
}
impl Default for UserStorage {
    fn default() -> Self {
        Self::new()
    }
}
