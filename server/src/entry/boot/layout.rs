//! Freeze the supervisor windows before any later table or record issue.
//! Retained extents describe virtual addresses. Private backing describes
//! physical pages, never to be inferred from equal numeric addresses.
use metal::memory::mmu::internal::layout::{Error, Input, Pages, Plan};

/// Every arena that can grow permanent references must already be covered
/// in full. Individually retired temporary aliases are not permanent arenas.
/// The source owner still establishes RAM provenance and retires old paths.
pub fn prepare<'a>(
    input: Input<'a>,
    retained: &[Pages],
    private_backing: &[Pages],
) -> Result<Plan<'a>, Error> {
    for &extent in retained {
        if !input.reserved.iter().any(|r| r.contains(extent))
            && !input.fixed.iter().any(|m| m.virtual_pages.contains(extent))
        {
            return Err(Error::Capacity);
        }
    }
    let plan = Plan::new(input)?;
    for &physical in private_backing {
        plan.exclude_backing(physical)?;
    }
    Ok(plan)
}
