//! A CPU table retains the descriptor rules for its exact admitted profile.
use crate::{
    memory::mmu::treaty::{LeafAccess, Memory, Privilege},
    model::PhysicalAddress,
};

/// Native descriptor rules for one family of CPU translation profiles.
///
/// # Safety
/// For every admitted profile, encode only representable and aligned pages,
/// enforce the requested permissions and memory attributes, and accept only
/// the hardware mutations permitted by that profile. All implementations for
/// an equal profile must agree on these rules throughout the tree's lifetime.
pub unsafe trait DescriptorEncoding<P>: Sync + core::fmt::Debug {
    fn branch(&self, profile: P, address: PhysicalAddress) -> Option<u64>;
    fn leaf(
        &self,
        profile: P,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64>;
    fn matches_branch(&self, profile: P, address: PhysicalAddress, observed: u64) -> bool {
        self.branch(profile, address) == Some(observed)
    }
    fn matches_leaf(&self, _profile: P, expected: u64, observed: u64) -> bool {
        expected == observed
    }
    /// Qualify a live predecessor's subtree, rejecting recursive branches.
    fn inherited(&self, _profile: P, _root: PhysicalAddress, _entry: u64) -> Option<u64> {
        None
    }
    /// Recover a normal, non-executable user page with the required access.
    fn user_data(&self, _profile: P, _entry: u64, _write: bool) -> Option<PhysicalAddress> {
        None
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CpuFormat<P: 'static> {
    pub(super) profile: P,
    pub(super) encoding: &'static dyn DescriptorEncoding<P>,
}
impl<P> CpuFormat<P> {
    pub const fn new(profile: P, encoding: &'static dyn DescriptorEncoding<P>) -> Self {
        Self { profile, encoding }
    }
}
impl<P: PartialEq> PartialEq for CpuFormat<P> {
    fn eq(&self, other: &Self) -> bool {
        self.profile == other.profile
    }
}
impl<P: Eq> Eq for CpuFormat<P> {}
