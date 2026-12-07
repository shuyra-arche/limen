
#[allow(dead_code)]
fn escape(source: HoldingAccess<Permit>, narrowed: Permit) {
    let mut work = TurnWorkspace::<1>::new();
    let plan = work.plan();
    let _ = plan.acquire(TurnMode::Slow, |held| {
        Derivation::new(held, source, narrowed, DeriveSeal(()), |_, _| {})
    });
}
