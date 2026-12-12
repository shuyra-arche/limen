//! Image-owned positions for a pair of actual, page-sized metadata groups.
use limen_server::{
    basis::pend::{EdgeMaterial, PendPool},
    entry::boot::metadata::{Groups, PendStorage},
    utils::allocator::treaty::{Allowance, LookupObservation, pool::Pool},
};
use metal::{
    memory::access::treaty::ram::MappedRange,
    model::{Alignment, ByteLength, PhysicalRange},
};

pub(crate) struct Storage<P: 'static>(PendStorage<P>);
impl<P: Copy + Send + Sync> Storage<P> {
    pub(crate) const fn new() -> Self {
        Self(PendStorage::new())
    }
    #[inline(never)]
    pub(crate) unsafe fn fund(
        &'static mut self,
        allowance: &Allowance,
        physical: PhysicalRange,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    ) -> Funding<P> {
        assert_eq!(physical.length(), ByteLength::new(8192));
        let (records, edges) = physical
            .split(physical.start().advance(ByteLength::new(4096)).unwrap())
            .unwrap();
        let mut groups = self
            .0
            .prepare(records, edges, Alignment::new(4096).unwrap())
            .unwrap();
        let (pend, edges) =
            unsafe { groups.install(allowance, mapped, &mut [LookupObservation::EMPTY; 3]) }
                .unwrap();
        Funding {
            pend,
            groups,
            edges,
        }
    }
}
pub(crate) struct Funding<P: 'static> {
    pub pend: &'static PendPool<P>,
    groups: Groups<P>,
    pub(crate) edges: &'static Pool<'static, EdgeMaterial>,
}
impl<P> Funding<P> {
    pub(crate) unsafe fn finish(mut self) {
        unsafe { self.groups.finish() }.unwrap();
    }
}
