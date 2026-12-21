//! Observe the actual retained mappings during execution of one accepted copy.

use super::{CareCopy, grip};

pub(crate) fn while_copy_executing(
    copy: &'static CareCopy,
    ids: [grip::Id; 2],
    mut inspect: impl FnMut(),
) {
    let mut calls = 0;
    // Same admitted pair, both before touching memory and after the last
    // byte access but before Release publication.
    unsafe {
        copy.run_copy(ids, || {
            calls += 1;
            inspect();
        })
    }
    .unwrap();
    assert_eq!(calls, 2);
    unsafe { copy.run_copy(ids, || panic!("replayed byte access")) }.unwrap();
}

impl super::Flat {
    /// Check the physical ledger directly, independently of the receiver
    /// found through the Slot, both before and after mapping adoption.
    pub(crate) fn check_copy_participant(
        &self,
        slot: crate::basis::hold::HeldAt,
        round: super::CareId,
        id: grip::Id,
        original: &'static CareCopy,
        other: &'static CareCopy,
    ) {
        use super::CareReceiver;
        self.with_slot(slot, super::TurnMode::Fast, |held, cell| {
            assert_eq!(
                cell.check_maintenance_receiver(held, round, id, CareReceiver::Copy(other).id()),
                Err(crate::basis::material::Error::Scope),
            );
            cell.check_maintenance_receiver(held, round, id, CareReceiver::Copy(original).id())?;
            Ok(())
        })
        .unwrap()
    }
}
