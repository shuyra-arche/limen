//! One original leaf in a quiescent, fully retained device translation tree.
use super::{Format, LeafAccess, Root};
use crate::memory::mmu::{
    descriptor::{self, LiveEntry},
    table::{
        TableError, TableId, TableStore,
        path::{self, Path, Position},
    },
    treaty::TableMaterial,
};
use crate::model::{ByteLength, ExternalAddress, ExternalRange, PhysicalAddress, PhysicalRange};

/// An exclusive offline edit interval for the original retained tree.
pub struct IdleEdit<'a, M: TableMaterial, F: Format>(&'a mut Root<M, F>);

/// Linear ownership of the exact descriptor through binding and withdrawal.
/// The frame and physical access must be kept by the original consumer.
#[must_use]
pub struct Leaf {
    root: TableId,
    table: TableId,
    address: ExternalAddress,
    descriptor: u64,
}

impl Leaf {
    /// The exact device interval validated before this leaf was published.
    /// Observation does not establish binding, command or removal authority.
    pub fn range(&self) -> ExternalRange {
        self.address
            .range(ByteLength::new(descriptor::PAGE_BYTES))
            .expect("validated leaf")
    }
}

impl<M: TableMaterial, F: Format> Root<M, F> {
    /// # Safety
    /// Settle all original devices, commands, caches and walks and exclude
    /// installations for this borrow. Keep the original table mappings valid.
    pub unsafe fn edit_idle(&mut self) -> IdleEdit<'_, M, F> {
        IdleEdit(self)
    }
}

impl<'a, M: TableMaterial, F: Format> IdleEdit<'a, M, F> {
    fn leaf(
        &self,
        address: ExternalAddress,
        mode: M::Mode,
    ) -> Result<(Position<M, F>, usize), TableError<M::Error>> {
        let raw = address.get();
        if !raw.is_multiple_of(descriptor::PAGE_BYTES) || !self.0.format().accepts_iova(raw) {
            return Err(TableError::Layout);
        }
        let indices = [0, 1, 2].map(|level| {
            ((raw >> (descriptor::PAGE_SHIFT + level * descriptor::LEVEL_BITS)) as usize)
                & (descriptor::TABLE_ENTRIES - 1)
        });
        let tree = &*self.0;
        let (path, _) = unsafe {
            path::walk(
                tree.table,
                tree.id(),
                &indices[..tree.format().levels()],
                mode,
            )
        }?;
        match path {
            Path::Leaf(position) => Ok((position, indices[0])),
            Path::Missing { .. } => Err(TableError::Scope),
        }
    }

    /// Discover the original frozen leaf position for joint admission. The
    /// exclusive editor keeps the ancestor path stable through publication.
    pub(crate) fn prepare_page(
        self,
        address: ExternalAddress,
        physical: PhysicalRange,
        access: impl Into<LeafAccess>,
        mode: M::Mode,
    ) -> Result<PreparedPage<'a, M>, TableError<M::Error>> {
        if physical.length().get() != descriptor::PAGE_BYTES {
            return Err(TableError::Layout);
        }
        let interval = address.range(physical.length()).ok_or(TableError::Layout)?;
        if !self.0.format().accepts_iova(interval.end().get() - 1) {
            return Err(TableError::Layout);
        }
        let descriptor = self
            .0
            .format()
            .leaf_word(physical.start().get(), access.into())
            .ok_or(TableError::Layout)?;
        let (position, index) = self.leaf(address, mode)?;
        let material = position.store.material_slot(position.id)?;
        Ok(PreparedPage {
            table: position.store,
            parent: position.parent,
            material,
            index,
            receipt: Leaf {
                root: self.0.id(),
                table: position.id,
                address,
                descriptor,
            },
            exclusive: core::marker::PhantomData,
        })
    }

    /// Install one data page in a prepaid, already linked leaf table.
    ///
    /// # Safety
    /// Authorize and retain the original frame and DMA visibility for every
    /// subsequent installation and access through its complete retirement.
    pub unsafe fn map_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalAddress,
        access: impl Into<LeafAccess>,
        mode: M::Mode,
    ) -> Result<Leaf, TableError<M::Error>> {
        let frame = physical
            .range(ByteLength::new(descriptor::PAGE_BYTES))
            .ok_or(TableError::Layout)?;
        let prepared = IdleEdit(&mut *self.0).prepare_page(address, frame, access, mode)?;
        let mut workspace = M::workspace::<2>();
        let mut plan = M::start_plan(&mut workspace);
        prepared.plan(&mut plan);
        M::acquire(plan, mode, |held| {
            let checked = prepared.check(held)?;
            Ok(unsafe { checked.publish(held) })
        })?
    }

    /// Remove only the original leaf. Rejection returns the same obligation.
    pub fn unmap_page(
        &mut self,
        leaf: Leaf,
        mode: M::Mode,
    ) -> Result<(), (Leaf, TableError<M::Error>)> {
        let remove = || {
            if leaf.root != self.0.id() {
                return Err(TableError::Scope);
            }
            let (position, index) = self.leaf(leaf.address, mode)?;
            if position.id != leaf.table {
                return Err(TableError::Scope);
            }
            remove_entry(position, index, leaf.descriptor, mode)
        };
        remove().map_err(|error| (leaf, error))
    }
}

/// A paid position in the original path. It cannot outlive the exclusive
/// offline editor. No descriptor has changed and no frame has been exposed.
pub struct PreparedPage<'a, M: TableMaterial> {
    table: &'static dyn LeafTable<M>,
    parent: Option<(TableId, usize)>,
    material: &'static M::Slot,
    index: usize,
    receipt: Leaf,
    exclusive: core::marker::PhantomData<&'a mut dyn LeafTable<M>>,
}

trait LeafTable<M: TableMaterial> {
    fn plan(&'static self, plan: &mut M::Plan<'_, '_>);

    fn empty_entry(
        &'static self,
        prepared: &PreparedPage<'_, M>,
        held: &mut M::Access<'_>,
    ) -> Result<LiveEntry, TableError<M::Error>>;

    /// # Safety
    /// Hold the original checked position in the same protected Turn.
    unsafe fn publish(&self, entry: LiveEntry, descriptor: u64);
}

impl<M: TableMaterial, F: Format> LeafTable<M> for TableStore<M, F> {
    fn plan(&'static self, plan: &mut M::Plan<'_, '_>) {
        self.plan_publication(plan);
    }

    fn empty_entry(
        &'static self,
        prepared: &PreparedPage<'_, M>,
        held: &mut M::Access<'_>,
    ) -> Result<LiveEntry, TableError<M::Error>> {
        let position = Position {
            store: self,
            id: prepared.receipt.table,
            parent: prepared.parent,
        };
        let (state, mut material) = M::together(prepared.material, held, &self.state);
        self.check(state, position.id)?;
        let page = position.page(&mut state.node)?;
        let bytes = unsafe { page.material.live(&mut material) }.map_err(TableError::Material)?;
        let entry = LiveEntry::locate(bytes, prepared.index).ok_or(TableError::Layout)?;
        if unsafe { entry.read() } != 0 {
            return Err(TableError::Occupied);
        }
        Ok(entry)
    }

    unsafe fn publish(&self, entry: LiveEntry, descriptor: u64) {
        unsafe {
            entry.write(descriptor);
            self.format
                .publish(entry.address(), core::mem::size_of::<u64>());
        }
    }
}

impl<'a, M: TableMaterial> PreparedPage<'a, M> {
    pub fn range(&self) -> ExternalRange {
        self.receipt.range()
    }

    pub fn plan(&self, plan: &mut M::Plan<'_, '_>) {
        self.table.plan(plan);
        M::plan(self.material, plan);
    }

    pub fn check<'turn>(
        self,
        held: &mut M::Access<'turn>,
    ) -> Result<CheckedPage<'a, 'turn, M>, TableError<M::Error>> {
        let entry = self.table.empty_entry(&self, held)?;
        Ok(CheckedPage {
            entry,
            table: self.table,
            receipt: self.receipt,
            turn: core::marker::PhantomData,
            exclusive: self.exclusive,
        })
    }
}

/// The live entry belongs to a page pinned through the original joint Turn.
pub struct CheckedPage<'a, 'turn, M: TableMaterial> {
    table: &'static dyn LeafTable<M>,
    entry: LiveEntry,
    receipt: Leaf,
    turn: core::marker::PhantomData<&'turn ()>,
    exclusive: core::marker::PhantomData<&'a mut dyn LeafTable<M>>,
}
impl<'turn, M: TableMaterial> CheckedPage<'_, 'turn, M> {
    /// # Safety
    /// Publish in the same original protected Turn. Retain the exact data
    /// frame and authorize all sources before installation.
    pub unsafe fn publish(self, _held: &mut M::Access<'turn>) -> Leaf {
        unsafe { self.table.publish(self.entry, self.receipt.descriptor) };
        self.receipt
    }
}

fn remove_entry<M: TableMaterial, F: Format>(
    position: Position<M, F>,
    index: usize,
    expected: u64,
    mode: M::Mode,
) -> Result<(), TableError<M::Error>> {
    position.store.with_node(position.id, mode, |node, held| {
        let page = position.page(node)?;
        let bytes = unsafe { page.material.live(held) }.map_err(TableError::Material)?;
        let entry = LiveEntry::locate(bytes, index).ok_or(TableError::Layout)?;
        if unsafe { entry.read() } != expected {
            return Err(TableError::Scope);
        }
        unsafe {
            entry.write(0);
            position
                .store
                .format
                .publish(entry.address(), core::mem::size_of::<u64>());
        }
        Ok(())
    })
}
