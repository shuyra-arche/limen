//! A CPU table retains the descriptor rules for its exact admitted profile.
use crate::{
    memory::mmu::treaty::{LeafAccess, Memory, Privilege},
    model::{InternalAddress, InternalRange, PhysicalAddress},
};

/// Native descriptor rules for one family of CPU translation profiles.
///
/// # Safety
/// For every admitted profile, encode only representable and aligned pages,
/// enforce the requested permissions and memory attributes, and accept only
/// the hardware mutations permitted by that profile. All implementations for
/// an equal profile must agree on these rules throughout the tree's lifetime.
pub unsafe trait DescriptorEncoding<P>: Sync + core::fmt::Debug {
    /// Geometry must fit the common 512-entry table and its five-level budget.
    fn levels(&self, profile: P) -> usize;
    fn index(&self, profile: P, address: InternalAddress, level: usize) -> Option<usize>;
    fn canonical(&self, profile: P, range: InternalRange) -> bool;
    fn predecessor(&self, profile: P) -> Inheritance;
    fn user_branches(&self, _profile: P) -> bool {
        true
    }
    fn editable_user(&self, _profile: P) -> bool {
        false
    }
    fn admits_user_range(&self, _profile: P, _range: InternalRange) -> bool {
        false
    }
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

/// How a second installation may retain the original firmware branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Inheritance {
    Independent,
    OriginalRoot { mutable_bits: u64 },
    PairedRoot,
}

use core::{
    any::{Any, TypeId},
    fmt,
    mem::MaybeUninit,
};

/// A profile travels by value, including in a frozen table. No pointer
/// refers to the constructor's stack. Only its original encoding can
/// interpret these bytes. Padding is never observed or compared.
#[derive(Clone, Copy)]
struct Profile([MaybeUninit<u64>; 2]);

#[derive(Clone, Copy)]
pub struct InternalFormat {
    profile: Profile,
    rules: &'static Rules,
}

struct Rules {
    provider: fn() -> TypeId,
    identity: fn() -> TypeId,
    equal: fn(&Profile, &Profile) -> bool,
    debug: fn(&Profile, &mut fmt::Formatter<'_>) -> fmt::Result,
    levels: fn(&Profile) -> usize,
    index: fn(&Profile, InternalAddress, usize) -> Option<usize>,
    canonical: fn(&Profile, InternalRange) -> bool,
    predecessor: fn(&Profile) -> Inheritance,
    user_branches: fn(&Profile) -> bool,
    editable_user: fn(&Profile) -> bool,
    admits_user_range: fn(&Profile, InternalRange) -> bool,
    branch: fn(&Profile, PhysicalAddress) -> Option<u64>,
    leaf: fn(&Profile, PhysicalAddress, usize, Privilege, LeafAccess, Memory) -> Option<u64>,
    matches_branch: fn(&Profile, PhysicalAddress, u64) -> bool,
    matches_leaf: fn(&Profile, u64, u64) -> bool,
    inherited: fn(&Profile, PhysicalAddress, u64) -> Option<u64>,
    user_data: fn(&Profile, u64, bool) -> Option<PhysicalAddress>,
}

impl Profile {
    /// # Safety
    /// P is the Copy type written by bind, with the original alignment.
    unsafe fn read<P: Copy>(&self) -> P {
        unsafe { self.0.as_ptr().cast::<P>().read() }
    }
}

/// Each descriptor provider is immutable and carries no instance state.
/// Physical controller identity is held by Usage, outside this binding.
pub trait CpuFormat<P>: DescriptorEncoding<P> + 'static {
    const ENCODING: &'static Self;
}

impl InternalFormat {
    pub fn bind<E: CpuFormat<P>, P: Copy + Eq + fmt::Debug + Send + Sync + Any>(
        profile: P,
    ) -> Self {
        const {
            assert!(size_of::<P>() <= size_of::<Profile>());
            assert!(align_of::<P>() <= align_of::<Profile>());
        }
        let mut storage = Profile([MaybeUninit::uninit(); 2]);
        // The storage and this monomorphized table are created together.
        // No API can replace either one independently.
        unsafe { storage.0.as_mut_ptr().cast::<P>().write(profile) };
        let result = Self {
            profile: storage,
            rules: &Rules {
                provider: TypeId::of::<E>,
                identity: TypeId::of::<P>,
                equal: |a, b| unsafe { a.read::<P>() == b.read::<P>() },
                debug: |a, f| unsafe { a.read::<P>().fmt(f) },
                levels: |p| E::ENCODING.levels(unsafe { p.read::<P>() }),
                index: |p, address, level| {
                    E::ENCODING.index(unsafe { p.read::<P>() }, address, level)
                },
                canonical: |p, range| E::ENCODING.canonical(unsafe { p.read::<P>() }, range),
                predecessor: |p| E::ENCODING.predecessor(unsafe { p.read::<P>() }),
                user_branches: |p| E::ENCODING.user_branches(unsafe { p.read::<P>() }),
                editable_user: |p| E::ENCODING.editable_user(unsafe { p.read::<P>() }),
                admits_user_range: |p, range| {
                    E::ENCODING.admits_user_range(unsafe { p.read::<P>() }, range)
                },
                branch: |p, address| E::ENCODING.branch(unsafe { p.read::<P>() }, address),
                leaf: |p, address, level, privilege, access, memory| {
                    E::ENCODING.leaf(
                        unsafe { p.read::<P>() },
                        address,
                        level,
                        privilege,
                        access,
                        memory,
                    )
                },
                matches_branch: |p, address, observed| {
                    E::ENCODING.matches_branch(unsafe { p.read::<P>() }, address, observed)
                },
                matches_leaf: |p, expected, observed| {
                    E::ENCODING.matches_leaf(unsafe { p.read::<P>() }, expected, observed)
                },
                inherited: |p, root, entry| {
                    E::ENCODING.inherited(unsafe { p.read::<P>() }, root, entry)
                },
                user_data: |p, entry, write| {
                    E::ENCODING.user_data(unsafe { p.read::<P>() }, entry, write)
                },
            },
        };
        assert!((1..=super::format::MAX_LEVELS).contains(&result.levels()));
        result
    }

    pub fn profile<P: Copy + 'static>(&self) -> Option<P> {
        ((self.rules.identity)() == TypeId::of::<P>()).then(|| unsafe { self.profile.read::<P>() })
    }
    pub(in crate::memory::mmu) fn levels(&self) -> usize {
        (self.rules.levels)(&self.profile)
    }
    pub(in crate::memory::mmu) fn index(
        &self,
        address: InternalAddress,
        level: usize,
    ) -> Option<usize> {
        (self.rules.index)(&self.profile, address, level)
    }
    pub(in crate::memory::mmu) fn is_canonical_range(&self, range: InternalRange) -> bool {
        (self.rules.canonical)(&self.profile, range)
    }
    pub(in crate::memory::mmu) fn predecessor(&self) -> Inheritance {
        (self.rules.predecessor)(&self.profile)
    }
    pub(in crate::memory::mmu) fn user_branches(&self) -> bool {
        (self.rules.user_branches)(&self.profile)
    }
    pub(in crate::memory::mmu) fn editable_user(&self) -> bool {
        (self.rules.editable_user)(&self.profile)
    }
    pub(in crate::memory::mmu) fn admits_user_range(&self, range: InternalRange) -> bool {
        (self.rules.admits_user_range)(&self.profile, range)
    }
    pub(in crate::memory::mmu) fn branch(&self, address: PhysicalAddress) -> Option<u64> {
        (self.rules.branch)(&self.profile, address)
    }
    pub(in crate::memory::mmu) fn encode_leaf(
        &self,
        address: PhysicalAddress,
        level: usize,
        privilege: Privilege,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        (self.rules.leaf)(&self.profile, address, level, privilege, access, memory)
    }
    pub(in crate::memory::mmu) fn matches_branch(
        &self,
        address: PhysicalAddress,
        observed: u64,
    ) -> bool {
        (self.rules.matches_branch)(&self.profile, address, observed)
    }
    pub(in crate::memory::mmu) fn matches_leaf(&self, expected: u64, observed: u64) -> bool {
        (self.rules.matches_leaf)(&self.profile, expected, observed)
    }
    pub fn inherited(&self, root: PhysicalAddress, entry: u64) -> Option<u64> {
        (self.rules.inherited)(&self.profile, root, entry)
    }
    pub fn user_data(&self, entry: u64, write: bool) -> Option<PhysicalAddress> {
        (self.rules.user_data)(&self.profile, entry, write)
    }
}
impl fmt::Debug for InternalFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.rules.debug)(&self.profile, f)
    }
}
impl PartialEq for InternalFormat {
    fn eq(&self, other: &Self) -> bool {
        (self.rules.provider)() == (other.rules.provider)()
            && (self.rules.identity)() == (other.rules.identity)()
            && (self.rules.equal)(&self.profile, &other.profile)
    }
}
impl Eq for InternalFormat {}
