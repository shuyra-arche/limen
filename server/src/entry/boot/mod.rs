//! Server startup begins in [major]. The primary freezes the layout before
//! the native root switch. [Successor::installed] founds the Room and Units,
//! closes the Start writer, launches the peer and switches to its own Minor.
//! Only major::arrive can Seal and hand work to K. The peer enters through
//! minor::enter and waits on its own stack. Both attach and run the same
//! ordinary execution dispatcher.
#[cfg(limen_target)]
mod founding;
#[cfg(limen_target)]
mod major;
#[cfg(limen_target)]
mod minor;
#[cfg(limen_target)]
pub use founding::{Payload, Supply};
#[cfg(limen_target)]
pub use major::{Geometry, Installed, Platform, Successor, major};
#[cfg(limen_target)]
pub use seal::Departure;
native_fixture! {
    #[path = "../../../tests/entry/boot/observer.rs"]
    pub mod observer;
}
mod handoff;
pub mod layout;
mod physical;
mod regions;
#[cfg(limen_target)]
mod seal;
#[cfg(limen_target)]
mod startup;
#[cfg(limen_target)]
use crate::utils::allocator::treaty::RegionDescription;
#[cfg(limen_target)]
use metal::model::ByteLength;

pub use handoff::Boot;
#[cfg(limen_target)]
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

#[cfg(limen_target)]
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
