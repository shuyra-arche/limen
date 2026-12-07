
#[allow(dead_code)]
fn wrong_domain(
    held: &mut TurnAccess<'_>,
    source: HoldingAccess<crate::basis::unit::UnitPermit>,
    narrowed: crate::basis::unit::UnitPermit,
) {
    let _ = Derivation::new(held, source, narrowed, DeriveSeal(()));
}
