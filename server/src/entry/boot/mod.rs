//! Server startup begins in [major()]. The primary freezes the layout before
//! the native root switch. [Successor::installed] founds the Room and Units,
//! closes the Start writer, launches admitted peers and switches to its dispatcher stack.
//! Only major::arrive can Seal and hand work to K. Each peer enters through
//! minor::enter and waits on its own stack. All attach and run the same
//! ordinary execution dispatcher.
mod arena;
pub use arena::{Arena, Capacity, Reclaimed, TableStorage, Tables};
mod direct;
pub use direct::{Direct, DirectStorage, Region};
mod founding;
mod kernel;
mod tree;
mod user;
pub use kernel::{KernelCandidate, KernelRoot, KernelStorage};
pub use tree::Tree;
pub use user::{Node, Resident, UserPublication, UserStorage};
mod major;
pub mod metadata;
mod minor;
pub use crate::units::dispatch::{Endpoint, Partner, Service};
pub use founding::{Payload, Supply, Work};
pub use major::major;
pub use major::{Geometry, Memory, Platform, Successor, Workload};
pub use minor::{Delivery, Launch};
pub use seal::Departure;
native_fixture! {
    #[path = "../../../tests/entry/boot/observer.rs"]
    pub mod observer;
}
mod handoff;
pub mod layout;
mod physical;
mod regions;
mod seal;
mod startup;
use crate::utils::allocator::treaty::RegionDescription;
use metal::model::ByteLength;

pub use handoff::Boot;
pub use handoff::RootCageSeed;
use metal::description::treaty::acpi;
use metal::{
    description::treaty::devicetree::{
        self,
        memory::{DtbMemory, Source},
    },
    firmware::treaty::map::{FirmwareMap, FirmwareRegion},
};
pub use physical::{Condition, Exclusion, Exclusions, Occupant, Retirement};
pub use regions::{RegionError, Regions};

impl Boot<'_> {
    /// Organize the part of the firmware RAM backed by retirement evidence.
    pub fn regions<'a>(
        &'a self,
        granule: ByteLength,
        retirement: Option<&'a Retirement>,
        storage: &'a mut [Option<RegionDescription>],
    ) -> Result<Regions<'a>, RegionError> {
        Regions::organize(self, &self.exclusions(), granule, retirement, storage)
    }

    pub fn exclusions(&self) -> Exclusions<'_> {
        let [major, trap] = self.physical_stacks();
        self.exclusions_for(major, trap)
    }
}

#[cfg(test)]
#[path = "../../../tests/entry/boot/mod.rs"]
pub(crate) mod tests;
