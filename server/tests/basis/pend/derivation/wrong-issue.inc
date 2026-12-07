
#[allow(dead_code)]
fn wrong_issue(supply: RootSupply<Permit>, held: &mut TurnAccess<'_>, root: crate::basis::pend::RootRef, permit: Permit) {
    let _ = supply.issue(held, root, permit, DeriveSeal(()), |_, _| {});
}
